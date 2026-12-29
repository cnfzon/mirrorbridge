//! The commands that wait for their dispatch.
//!
//! The queue holds data and the rules that need nothing but the queue. What a lost
//! command means for the phone is decided in `dispatch`.
//!
//! Everything has a limit: the number of entries, their variable data, the pressed
//! keys, and for each of the at most two open gestures one mark for each finger that is
//! down.

use std::collections::{BTreeSet, VecDeque};
use std::fmt;

use mirrorbridge_contracts::{
    CommandEnvelope, CommandIdentity, Contact, ControlCommand, CoordinateMode, Phase,
};

use crate::admission::Refusal;

/// Commands that can wait at the same time (spec section 3.7). `[ASSUMPTION]`
pub const MAX_QUEUED: usize = 64;
/// Text, clipboard contents and contacts of all waiting commands together, in bytes.
/// `[ASSUMPTION]`
pub const MAX_QUEUED_BYTES: usize = 64 * 1024;
/// Keys that can be pressed at the same time. `[ASSUMPTION]`
pub const MAX_PRESSED_KEYS: usize = 32;
/// How long a movement may wait (spec section 3.7). `[ASSUMPTION]`
pub const MOVE_TTL_US: u64 = 50_000;
/// How long a tap and every other command without a value of its own may wait (spec
/// section 3.7 for the tap). `[ASSUMPTION]`
pub const TAP_TTL_US: u64 = 200_000;
/// How long text and access to the clipboard may wait. They refer to no picture.
/// `[ASSUMPTION]`
pub const TEXT_TTL_US: u64 = 1_000_000;
/// How long a command waits for the answer to a probe (ADR-0002, point 6).
pub const EVIDENCE_WAIT_US: u64 = 250_000;

/// A command that waits for its dispatch.
///
/// `Debug` shows only what the envelope shows.
#[derive(Debug, Clone, PartialEq)]
pub struct QueuedCommand {
    /// The command. Its sequence is 0, because it gets one only at its dispatch.
    pub envelope: CommandEnvelope,
    /// When it entered the queue, in monotonic microseconds.
    pub queued_us: u64,
}

/// Names one submitted command for the life of the process.
///
/// It says nothing about a dispatch: that has a [`CommandIdentity`] with a sequence, and
/// the numbers of both are independent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct InputIdentity {
    /// The session that the command was created for.
    pub session_id: u128,
    /// The number that the window gave it in this session.
    pub input_id: u64,
}

/// What happened to one submitted command. Each one gets at most one of these.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandOutcome {
    /// It goes to the backend under this identity. Its delivery is reported there.
    Dispatched(CommandIdentity),
    /// Another submitted command does its work, and gets an outcome of its own.
    MergedInto(InputIdentity),
    /// Proven: nothing was handed to the backend.
    NotSent(Refusal),
}

/// The outcome of one submitted command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommandResult {
    /// The command.
    pub input: InputIdentity,
    /// What happened.
    pub outcome: CommandOutcome,
}

/// Something that stays pressed until another command ends it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Held {
    Gesture(u64),
    Key(u16),
}

/// A movement within a gesture: the gesture, and the finger if it is a touch.
pub(crate) type GestureMove = (u64, Option<u8>);

/// How a command changes what is pressed, and what it needs.
pub(crate) trait Rules {
    /// What the command ends, if it is an `Up`, a key-up or a cancellation.
    fn ends(&self) -> Option<Held>;
    /// It is a movement.
    fn moves(&self) -> bool;
    /// It is a movement within a gesture.
    fn gesture_move(&self) -> Option<GestureMove>;
    /// It changes what is pressed.
    fn holds(&self) -> bool;
    /// It acts where earlier relative movements have brought the pointer: a press of a
    /// button, or a scroll without a position that counts (ADR-0010).
    fn is_aimed(&self, mode: CoordinateMode) -> bool;
    /// The modifier that it presses or releases, as a bit.
    fn modifier(&self) -> Option<u8>;
    /// It starts a new effect on the phone (ADR-0002, point 6, D4).
    fn starts_effect(&self) -> bool;
    /// How long it may wait after its creation.
    fn ttl_us(&self) -> u64;
    /// Size of its variable data in bytes.
    fn payload(&self) -> usize;
}

impl Rules for CommandEnvelope {
    fn ends(&self) -> Option<Held> {
        match &self.command {
            ControlCommand::PointerButton { pressed: false, .. } => {
                self.gesture_id.map(Held::Gesture)
            }
            ControlCommand::Touch {
                gesture_id,
                contact,
            } if matches!(contact.phase, Phase::Up | Phase::Cancel) => {
                Some(Held::Gesture(*gesture_id))
            }
            ControlCommand::CancelGesture { gesture_id } => Some(Held::Gesture(*gesture_id)),
            ControlCommand::Key {
                usage_id,
                pressed: false,
            } => Some(Held::Key(*usage_id)),
            _ => None,
        }
    }

    fn moves(&self) -> bool {
        match &self.command {
            ControlCommand::MoveRelative { .. } => true,
            ControlCommand::Touch { contact, .. } => contact.phase == Phase::Move,
            _ => false,
        }
    }

    fn gesture_move(&self) -> Option<GestureMove> {
        let finger = match &self.command {
            ControlCommand::Touch { contact, .. } => Some(contact.id),
            _ => None,
        };
        let gesture_id = self.gesture_id.filter(|_| self.moves())?;
        Some((gesture_id, finger))
    }

    fn holds(&self) -> bool {
        let starts = match &self.command {
            ControlCommand::PointerButton { pressed, .. } | ControlCommand::Key { pressed, .. } => {
                *pressed
            }
            ControlCommand::Touch { contact, .. } => contact.phase == Phase::Down,
            _ => false,
        };
        starts || self.ends().is_some()
    }

    fn is_aimed(&self, mode: CoordinateMode) -> bool {
        match &self.command {
            ControlCommand::PointerButton { pressed, .. } => *pressed,
            ControlCommand::Scroll { at, .. } => at.is_none() || !mode.accepts_absolute(),
            _ => false,
        }
    }

    fn modifier(&self) -> Option<u8> {
        match &self.command {
            ControlCommand::Key { usage_id, .. } => Keys::modifier(*usage_id),
            _ => None,
        }
    }

    fn starts_effect(&self) -> bool {
        !self.moves() && self.ends().is_none()
    }

    fn ttl_us(&self) -> u64 {
        match &self.command {
            _ if self.moves() => MOVE_TTL_US,
            ControlCommand::Text { .. }
            | ControlCommand::ClipboardRead
            | ControlCommand::ClipboardWrite { .. } => TEXT_TTL_US,
            _ => TAP_TTL_US,
        }
    }

    fn payload(&self) -> usize {
        match &self.command {
            ControlCommand::Text { text } | ControlCommand::ClipboardWrite { text } => text.len(),
            ControlCommand::MultiTouch { contacts } => contacts.len() * size_of::<Contact>(),
            _ => 0,
        }
    }
}

/// The pressed keys. `Debug` shows only how many (ADR-0004, point 8).
#[derive(Clone, PartialEq, Eq, Default)]
pub(crate) struct Keys(BTreeSet<u16>);

impl Keys {
    /// Control, Shift, Alt and GUI, left and right (HID usage page 7).
    const MODIFIERS: std::ops::RangeInclusive<u16> = 0xE0..=0xE7;

    pub const fn new() -> Self {
        Self(BTreeSet::new())
    }

    pub fn contains(&self, usage_id: u16) -> bool {
        self.0.contains(&usage_id)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }

    /// Whether the command fits what is pressed: a key goes down once, and goes up only
    /// after that.
    pub fn accepts(&self, command: &ControlCommand) -> bool {
        match command {
            ControlCommand::Key { usage_id, pressed } => self.contains(*usage_id) != *pressed,
            _ => true,
        }
    }

    pub fn is_full(&self) -> bool {
        self.0.len() >= MAX_PRESSED_KEYS
    }

    pub fn record(&mut self, command: &ControlCommand) {
        if let ControlCommand::Key { usage_id, pressed } = command {
            if *pressed {
                self.0.insert(*usage_id);
            } else {
                self.0.remove(usage_id);
            }
        }
    }

    /// One bit for each modifier. They change the meaning of other commands.
    pub fn modifiers(&self) -> u8 {
        let pressed = self.0.range(Self::MODIFIERS);
        pressed.fold(0, |bits, usage| {
            bits | Self::modifier(*usage).unwrap_or_default()
        })
    }

    fn modifier(usage_id: u16) -> Option<u8> {
        let is_one = Self::MODIFIERS.contains(&usage_id);
        is_one.then(|| 1 << (usage_id - Self::MODIFIERS.start()))
    }
}

impl fmt::Debug for Keys {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Keys({})", self.0.len())
    }
}

/// One waiting command and what the queue knows about it.
#[derive(Clone, PartialEq)]
pub(crate) struct Entry {
    pub input_id: u64,
    /// The modifiers that were pressed for the user when the command was submitted.
    pub modifiers: u8,
    pub command: QueuedCommand,
}

/// Without the modifiers (ADR-0004, point 8).
impl fmt::Debug for Entry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Entry")
            .field("input_id", &self.input_id)
            .field("command", &self.command)
            .finish_non_exhaustive()
    }
}

impl Entry {
    pub const fn envelope(&self) -> &CommandEnvelope {
        &self.command.envelope
    }
}

/// The first command waits for the answer to a probe (ADR-0002, point 6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Wait {
    pub input_id: u64,
    /// Never moves.
    pub until_us: u64,
    /// The evidence came in time. The command may still wait for something else.
    pub satisfied: bool,
}

#[derive(Clone, PartialEq, Default)]
pub(crate) struct CommandQueue {
    entries: VecDeque<Entry>,
    /// Sum of the variable data of all entries.
    bytes: usize,
    pub waiting: Option<Wait>,
    /// Open gestures whose newest movement was lost. They must not end normally (spec
    /// section 3.7). A newer movement removes the mark.
    lost_moves: BTreeSet<GestureMove>,
    /// Modifiers that the user holds although their press was lost, as bits. Whatever was
    /// meant together with them must not run without them.
    pub lost_modifiers: u8,
    /// The highest number that was submitted. A lower one is a repetition.
    pub last_input_id: u64,
}

/// Without the size of the variable data, which could be the length of a password, and
/// without the modifiers (ADR-0004, point 8).
impl fmt::Debug for CommandQueue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CommandQueue")
            .field("entries", &self.entries)
            .field("waiting", &self.waiting)
            .field("lost_moves", &self.lost_moves)
            .field("last_input_id", &self.last_input_id)
            .finish_non_exhaustive()
    }
}

impl CommandQueue {
    pub fn iter(&self) -> impl Iterator<Item = &Entry> + Clone {
        self.entries.iter()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn get(&self, index: usize) -> Option<&Entry> {
        self.entries.get(index)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// The caller changes neither the number nor the size of the variable data.
    pub fn get_mut(&mut self, index: usize) -> Option<&mut Entry> {
        self.entries.get_mut(index)
    }

    /// Whether another command with this much variable data fits.
    pub fn has_room(&self, payload: usize) -> bool {
        self.entries.len() < MAX_QUEUED && self.bytes + payload <= MAX_QUEUED_BYTES
    }

    /// Only the number of entries is in the way, so the loss of one helps.
    pub fn lacks_a_place(&self, payload: usize) -> bool {
        self.entries.len() >= MAX_QUEUED && self.bytes + payload <= MAX_QUEUED_BYTES
    }

    /// The caller asked [`has_room`](Self::has_room) first.
    pub fn push(&mut self, mut entry: Entry) {
        discard_spare_memory(&mut entry.command.envelope.command);
        self.bytes += entry.envelope().payload();
        self.entries.push_back(entry);
    }

    /// A cancellation goes before everything else. It has no variable data.
    pub fn push_front(&mut self, entry: Entry) {
        self.bytes += entry.envelope().payload();
        self.entries.push_front(entry);
    }

    pub fn remove(&mut self, index: usize) -> Option<Entry> {
        let entry = self.entries.remove(index)?;
        self.bytes -= entry.envelope().payload();
        self.waiting
            .take_if(|waiting| waiting.input_id == entry.input_id);
        Some(entry)
    }

    /// Empties the queue. The numbers of submitted commands go on.
    pub fn clear(&mut self) -> impl Iterator<Item = u64> + '_ {
        self.bytes = 0;
        self.waiting = None;
        self.lost_moves.clear();
        self.lost_modifiers = 0;
        self.entries.drain(..).map(|entry| entry.input_id)
    }

    /// The first command whose time is over.
    pub fn expired(&self, now_us: u64) -> Option<usize> {
        self.entries
            .iter()
            .position(|entry| now_us >= entry.envelope().deadline_us)
    }

    /// A movement that can make a place for `newcomer` without harm: one outside of a
    /// gesture that nothing behind it was aimed with, or the position of a finger that
    /// a later one replaces. The distances of a drag add up, so none of them can go.
    pub fn evictable(&self, newcomer: &CommandEnvelope, mode: CoordinateMode) -> Option<usize> {
        let mut entries = self.entries.iter();
        let last_aimed = entries.rposition(|entry| entry.envelope().is_aimed(mode));
        let last_aimed = if newcomer.is_aimed(mode) {
            Some(self.entries.len())
        } else {
            last_aimed
        };
        let free = self.entries.iter().enumerate().position(|(index, entry)| {
            let envelope = entry.envelope();
            let aims = last_aimed.is_some_and(|last| index < last);
            envelope.moves() && envelope.gesture_id.is_none() && !aims
        });
        free.or_else(|| {
            (0..self.entries.len()).find(|index| {
                let movement = self.entries[*index].envelope().gesture_move();
                movement.is_some_and(|m| {
                    m.1.is_some() && self.next_for(index + 1, m) == Some(Next::Move)
                })
            })
        })
    }

    /// What decides about a lost movement, at `from` or behind it. A later movement does
    /// so only for a finger. Whatever follows the end belongs to another press.
    pub fn next_for(&self, from: usize, movement: GestureMove) -> Option<Next> {
        let later = self.entries.iter().skip(from);
        let mut later = later.filter_map(|entry| Next::of(entry.envelope(), movement));
        later.find(|next| *next != Next::Move || movement.1.is_some())
    }

    pub fn mark_lost(&mut self, movement: GestureMove) {
        self.lost_moves.insert(movement);
    }

    /// A newer position brings a finger to where it belongs, and a cancelled contact
    /// belongs nowhere. The lost distance of a pointer stays lost.
    pub fn forgive(&mut self, envelope: &CommandEnvelope) {
        self.lost_moves.retain(|m| match Next::of(envelope, *m) {
            Some(Next::Move) => m.1.is_none(),
            Some(Next::Cancel) => false,
            Some(Next::End) | None => true,
        });
    }

    /// The command would end a gesture whose last movement was lost.
    pub fn ends_lost_move(&self, envelope: &CommandEnvelope) -> bool {
        let mut lost = self.lost_moves.iter();
        lost.any(|m| Next::of(envelope, *m) == Some(Next::End))
    }

    /// Forgets the marks of every gesture or finger that is not pressed any more.
    pub fn keep_lost_moves(&mut self, is_pressed: impl Fn(GestureMove) -> bool) {
        self.lost_moves.retain(|movement| is_pressed(*movement));
    }

    /// Every time at which the queue changes without an event.
    pub fn deadlines(&self) -> impl Iterator<Item = u64> + '_ {
        let expiries = self.entries.iter().map(|e| e.envelope().deadline_us);
        expiries.chain(self.waiting.map(|waiting| waiting.until_us))
    }
}

/// The window may hand over a short text in a large allocation. The queue counts what it
/// keeps, so it keeps only the contents. A boxed slice cannot own more than its length,
/// while `shrink_to_fit` promises nothing.
pub(crate) fn discard_spare_memory(command: &mut ControlCommand) {
    match command {
        ControlCommand::Text { text } | ControlCommand::ClipboardWrite { text } => {
            *text = std::mem::take(text).into_boxed_str().into_string();
        }
        ControlCommand::MultiTouch { contacts } => {
            *contacts = std::mem::take(contacts).into_boxed_slice().into_vec();
        }
        _ => {}
    }
}

/// What a command does with the finger or button of an earlier movement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Next {
    /// It moves on. The earlier position of a finger does not matter then.
    Move,
    /// It goes up, at the position of its last movement.
    End,
    /// It is cancelled, at no position.
    Cancel,
}

impl Next {
    fn of(envelope: &CommandEnvelope, movement: GestureMove) -> Option<Self> {
        if envelope.gesture_move() == Some(movement) {
            return Some(Self::Move);
        }
        let (gesture_id, finger) = movement;
        match &envelope.command {
            ControlCommand::CancelGesture { gesture_id: id } => {
                (*id == gesture_id).then_some(Self::Cancel)
            }
            ControlCommand::PointerButton { pressed: false, .. } => {
                let same = finger.is_none() && envelope.gesture_id == Some(gesture_id);
                same.then_some(Self::End)
            }
            ControlCommand::Touch {
                gesture_id: id,
                contact,
            } if *id == gesture_id && finger == Some(contact.id) => match contact.phase {
                Phase::Up => Some(Self::End),
                Phase::Cancel => Some(Self::Cancel),
                Phase::Down | Phase::Move => None,
            },
            _ => None,
        }
    }
}
