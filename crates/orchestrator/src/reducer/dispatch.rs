//! From a submitted command to its dispatch.
//!
//! One rule carries most of the safety: a command that will never be sent has
//! consequences for the commands of the same gesture or key, and [`Step::lose`] is the
//! only place that decides about them.

use mirrorbridge_contracts::{CommandEnvelope, ControlCommand, ErrorKind};
use mirrorbridge_control::CommandValidator;

use super::Step;
use crate::admission::{admit_to, Refusal};
use crate::coalesce::{merge, Merge};
use crate::control::RunningCommand;
use crate::effect::Effect;
use crate::liveness::Liveness;
use crate::pace::dispatch_rate;
use crate::queue::{
    CommandOutcome, CommandResult, Entry, GestureMove, Held, Keys, QueuedCommand, Rules, Wait,
    EVIDENCE_WAIT_US, MAX_QUEUED_BYTES,
};

/// What to do about the queue now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Decision {
    /// Nothing. An event or a deadline changes that.
    Idle,
    /// Hand this entry to the backend.
    Dispatch(usize),
    /// The first entry waits for the answer to a probe.
    Wait,
    /// Never send this entry.
    Reject(usize, Refusal),
}

/// What is pressed on the phone after some commands.
struct Pressed {
    validator: CommandValidator,
    keys: Keys,
}

impl Pressed {
    fn record(&mut self, envelope: &CommandEnvelope) {
        self.validator.record_dispatch(envelope);
        self.keys.record(&envelope.command);
    }
}

const EXPIRED: Refusal = Refusal::Rejected(ErrorKind::Timeout);

impl Step<'_> {
    fn conclude(&mut self, input_id: u64, outcome: CommandOutcome) {
        self.output
            .results
            .push(CommandResult { input_id, outcome });
    }

    // --- Submission ---------------------------------------------------------

    /// Takes a command into the queue, or refuses it.
    pub fn submit(&mut self, input_id: u64, stream_epoch: u64, mut envelope: CommandEnvelope) {
        if input_id <= self.s.queue.last_input_id {
            // A repetition. It says nothing about the first one.
            self.ignore();
            let refusal = Refusal::Rejected(ErrorKind::InvalidSequence);
            return self.conclude(input_id, CommandOutcome::NotSent(refusal));
        }
        self.s.queue.last_input_id = input_id;
        let now_us = self.core.now_us;
        let modifiers = match self.examine(stream_epoch, &mut envelope) {
            Ok(modifiers) => modifiers,
            Err((refusal, had_a_place)) => {
                self.conclude(input_id, CommandOutcome::NotSent(refusal));
                if had_a_place {
                    self.lose(&envelope, usize::MAX);
                }
                return;
            }
        };
        // Everything of the gesture that waits is pointless now.
        if let ControlCommand::CancelGesture { gesture_id } = envelope.command {
            self.remove_gesture(gesture_id);
            if !self.is_held(Held::Gesture(gesture_id)) {
                let outcome = CommandOutcome::NotSent(Refusal::GestureEnded);
                return self.conclude(input_id, outcome);
            }
        } else if self.s.queue.ends_lost_move(&envelope) {
            self.conclude(input_id, CommandOutcome::NotSent(Refusal::GestureEnded));
            return self.lose(&envelope, usize::MAX);
        }
        let movement = envelope.gesture_move();
        if !self.coalesce(input_id, &envelope) {
            let payload = envelope.payload();
            if self.s.queue.lacks_a_place(payload) {
                let index = self.s.queue.evictable();
                if let Some(entry) = index.and_then(|index| self.s.queue.remove(index)) {
                    let outcome = CommandOutcome::NotSent(Refusal::Evicted);
                    self.conclude(entry.input_id, outcome);
                }
            }
            if !self.s.queue.has_room(payload) {
                self.conclude(input_id, CommandOutcome::NotSent(Refusal::QueueFull));
                return self.lose(&envelope, usize::MAX);
            }
            let first = matches!(envelope.command, ControlCommand::CancelGesture { .. });
            let entry = Entry {
                input_id,
                modifiers,
                command: QueuedCommand {
                    envelope,
                    queued_us: now_us,
                },
            };
            if first {
                self.s.queue.push_front(entry);
            } else {
                self.s.queue.push(entry);
            }
        }
        if let Some(movement) = movement {
            self.s.queue.moved(movement);
        }
    }

    /// Checks everything that is known before the command waits. `Err` also says
    /// whether the command could have belonged to what is pressed now. `Ok` has the
    /// modifiers that are pressed for the user.
    fn examine(
        &self,
        stream_epoch: u64,
        envelope: &mut CommandEnvelope,
    ) -> Result<u8, (Refusal, bool)> {
        let now_us = self.core.now_us;
        let s = &self.s;
        let foreign = |kind| Err((Refusal::Rejected(kind), false));
        let own = |refusal| Err((refusal, true));
        if (stream_epoch, envelope.control_epoch) != (s.stream.epoch, s.control.epoch) {
            return foreign(ErrorKind::StaleSession);
        }
        if envelope.sequence != 0 || envelope.command == ControlCommand::ReleaseAll {
            // Only the reducer gives a sequence and releases everything.
            return own(Refusal::Rejected(ErrorKind::InvalidArgument));
        }
        if !s.is_open() {
            return Err((Refusal::GateClosed(s.gate()), false));
        }
        if envelope.created_us <= s.opened_us {
            return Err((Refusal::CreatedBeforeOpening, false));
        }
        // A cancellation goes first, so what waits does not matter to it.
        let cancelled = match envelope.command {
            ControlCommand::CancelGesture { gesture_id } => Some(gesture_id),
            _ => None,
        };
        let pressed = match cancelled {
            Some(_) => self.pressed(),
            None => self.projected(),
        };
        let (Some(capabilities), Some(pressed)) = (s.control.capabilities.as_ref(), pressed) else {
            return foreign(ErrorKind::TransportLost);
        };
        if cancelled.is_some() {
            // It belongs to no position, so it always gets the current numbers
            // (ADR-0003, point 3).
            envelope.geometry_epoch = s.geometry.epoch();
            envelope.capability_revision = capabilities.capability_revision;
        }
        if envelope.geometry_epoch != s.geometry.epoch() {
            return own(Refusal::Rejected(ErrorKind::StaleGeometry));
        }
        if envelope.capability_revision != capabilities.capability_revision {
            return own(Refusal::Rejected(ErrorKind::CapabilityChanged));
        }
        if envelope.created_us > now_us {
            return own(Refusal::Rejected(ErrorKind::InvalidArgument));
        }
        // The core owns the deadline. A caller can only make it earlier.
        let limit = envelope.created_us.saturating_add(envelope.ttl_us());
        envelope.deadline_us = envelope.deadline_us.min(limit);
        if now_us >= envelope.deadline_us {
            return own(EXPIRED);
        }
        if envelope.payload() > MAX_QUEUED_BYTES {
            return own(Refusal::TooLarge);
        }
        if dispatch_rate(capabilities.max_event_rate_hz).is_none() {
            return own(Refusal::Rejected(ErrorKind::UnsupportedOperation));
        }
        if cancelled.is_some_and(|id| !self.is_held(Held::Gesture(id))) {
            return Ok(0); // Nothing has to be sent.
        }
        // The check wants a sequence. The real one follows after the merging.
        envelope.sequence = 1;
        let checked = pressed.validator.check(envelope, capabilities);
        envelope.sequence = 0;
        match checked {
            // It ends or continues something that is not there.
            Err(ErrorKind::InvalidSequence) => return foreign(ErrorKind::InvalidSequence),
            Err(kind) => return own(Refusal::Rejected(kind)),
            Ok(()) => {}
        }
        if !pressed.keys.accepts(&envelope.command) {
            return foreign(ErrorKind::InvalidSequence);
        }
        if pressed.keys.is_full()
            && matches!(envelope.command, ControlCommand::Key { pressed: true, .. })
        {
            return own(Refusal::TooManyKeys);
        }
        Ok(pressed.keys.modifiers())
    }

    /// What will be pressed when everything that waits was sent.
    fn projected(&self) -> Option<Pressed> {
        let mut pressed = self.pressed()?;
        for entry in self.s.queue.iter() {
            pressed.record(entry.envelope());
        }
        Some(pressed)
    }

    /// What is pressed as far as the commands that were sent say.
    fn pressed(&self) -> Option<Pressed> {
        Some(Pressed {
            validator: self.s.control.validator.clone()?,
            keys: self.s.control.keys.clone(),
        })
    }

    fn is_held(&self, held: Held) -> bool {
        let control = &self.s.control;
        match held {
            Held::Gesture(id) => control.validator.as_ref().is_some_and(|v| v.is_active(id)),
            Held::Key(usage_id) => control.keys.contains(usage_id),
        }
    }

    /// Merges the command with its neighbor, if both together mean the same. Movements
    /// of the other fingers of a gesture do not separate them.
    fn coalesce(&mut self, input_id: u64, envelope: &CommandEnvelope) -> bool {
        let Some(mode) = self.s.control.mode() else {
            return false;
        };
        if self.core.keeps_every_input {
            return false;
        }
        let mut index = self.s.queue.len();
        while let Some(entry) = index.checked_sub(1).and_then(|i| self.s.queue.get(i)) {
            index -= 1;
            let older = entry.envelope();
            match merge(older, envelope, mode) {
                Some(Merge::Sum(command)) => {
                    let into = entry.input_id;
                    if let Some(entry) = self.s.queue.get_mut(index) {
                        let older = &mut entry.command.envelope;
                        older.command = command;
                        older.deadline_us = older.deadline_us.min(envelope.deadline_us);
                    }
                    let outcome = CommandOutcome::MergedInto { input_id: into };
                    self.conclude(input_id, outcome);
                    return true;
                }
                Some(Merge::Newest) => {
                    let modifiers = entry.modifiers;
                    let old_id = entry.input_id;
                    self.s.queue.remove(index);
                    self.s.queue.push(Entry {
                        input_id,
                        modifiers,
                        command: QueuedCommand {
                            envelope: envelope.clone(),
                            queued_us: self.core.now_us,
                        },
                    });
                    self.conclude(old_id, CommandOutcome::MergedInto { input_id });
                    return true;
                }
                None => {}
            }
            let same_gesture = older.gesture_id == envelope.gesture_id;
            let other_finger = matches!(older.command, ControlCommand::Touch { .. })
                && older.moves()
                && envelope.moves()
                && same_gesture;
            if !other_finger {
                return false;
            }
        }
        false
    }

    // --- Commands that are never sent ---------------------------------------

    /// Removes an entry and draws the consequences.
    fn drop_entry(&mut self, index: usize, refusal: Refusal) {
        let Some(entry) = self.s.queue.remove(index) else {
            return;
        };
        self.conclude(entry.input_id, CommandOutcome::NotSent(refusal));
        self.lose(entry.envelope(), index);
        self.drop_orphans();
    }

    /// The command will never be sent. `from` is the first entry that came after it.
    ///
    /// An `Up` or key-up that is lost leaves something pressed: that needs a cleanup if
    /// it is pressed on the phone, and otherwise its start is not sent either
    /// (ADR-0003, point 4 and G3).
    fn lose(&mut self, envelope: &CommandEnvelope, from: usize) {
        if let Some(held) = envelope.ends() {
            self.abandon(held, from);
        } else if let Some(movement) = envelope.gesture_move() {
            self.lose_move(movement, from);
        }
    }

    /// The last movement of a gesture must arrive before its end, or the gesture is
    /// cancelled (spec section 3.7).
    fn lose_move(&mut self, movement: GestureMove, from: usize) {
        if self.s.queue.moves_after(from, movement) {
            return;
        }
        if self.s.queue.ends_after(from, movement) {
            self.abandon(Held::Gesture(movement.0), from);
        } else {
            self.s.queue.mark_lost(movement);
        }
    }

    /// Something cannot end normally. If the phone may hold it, only a cleanup helps.
    /// Otherwise its start waits before `from`.
    fn abandon(&mut self, held: Held, from: usize) {
        if self.is_held(held) {
            self.needs_cleanup = true;
            return;
        }
        match held {
            Held::Gesture(id) => self.remove_gesture(id),
            Held::Key(usage_id) => {
                let down = ControlCommand::Key {
                    usage_id,
                    pressed: true,
                };
                let before = from.min(self.s.queue.len());
                let index = (0..before).rev().find(|index| {
                    let entry = self.s.queue.get(*index);
                    entry.is_some_and(|entry| entry.envelope().command == down)
                });
                if let Some(entry) = index.and_then(|index| self.s.queue.remove(index)) {
                    let outcome = CommandOutcome::NotSent(Refusal::GestureEnded);
                    self.conclude(entry.input_id, outcome);
                }
                self.drop_orphans();
            }
        }
    }

    /// Removes every waiting command of a gesture.
    fn remove_gesture(&mut self, gesture_id: u64) {
        let of_gesture = |entry: &Entry| entry.envelope().gesture_id == Some(gesture_id);
        loop {
            let index = self.s.queue.iter().position(of_gesture);
            let Some(entry) = index.and_then(|index| self.s.queue.remove(index)) else {
                break;
            };
            let outcome = CommandOutcome::NotSent(Refusal::GestureEnded);
            self.conclude(entry.input_id, outcome);
        }
        self.drop_orphans();
    }

    /// Removes commands whose beginning is gone: the rest of a gesture, a key-up, and
    /// whatever was meant together with a modifier that is not pressed the same way.
    fn drop_orphans(&mut self) {
        let capabilities = self.s.control.capabilities.clone();
        let (Some(mut pressed), Some(capabilities)) = (self.pressed(), capabilities) else {
            return;
        };
        let mut index = 0;
        while let Some(entry) = self.s.queue.get(index) {
            let envelope = entry.envelope();
            let gestures = pressed.validator.check_gestures(envelope, &capabilities);
            let fits = gestures.is_ok()
                && pressed.keys.accepts(&envelope.command)
                && (!envelope.starts_effect() || entry.modifiers == pressed.keys.modifiers());
            if fits {
                pressed.record(envelope);
                index += 1;
            } else if let Some(entry) = self.s.queue.remove(index) {
                let outcome = CommandOutcome::NotSent(Refusal::GestureEnded);
                self.conclude(entry.input_id, outcome);
            }
        }
        let validator = &pressed.validator;
        self.s.queue.keep_lost_moves(|id| validator.is_active(id));
    }

    /// Removes every command whose time is over.
    pub fn expire_commands(&mut self) {
        while let Some(index) = self.s.queue.expired(self.core.now_us) {
            self.drop_entry(index, EXPIRED);
        }
    }

    /// The gate is closed, so nothing may wait any more (ADR-0004, point 4).
    pub fn empty_queue(&mut self) {
        let outcome = CommandOutcome::NotSent(Refusal::GateClosed(self.s.gate()));
        let results = &mut self.output.results;
        let dropped = self.s.queue.clear();
        results.extend(dropped.map(|input_id| CommandResult { input_id, outcome }));
    }

    /// A command that changes what is pressed was not sent, although the state counts
    /// it as sent. Only a cleanup makes both agree again.
    pub fn not_sent(&mut self, command: RunningCommand) {
        if command.holds {
            self.needs_cleanup = true;
        } else if let Some(movement) = command.gesture_move {
            self.lose_move(movement, 0);
        }
    }

    // --- Dispatch -----------------------------------------------------------

    /// Sends at most one command. Runs only after the event of a transition, so a
    /// deadline that passed before cannot send what the event forbids.
    pub fn dispatch(&mut self) {
        let now_us = self.core.now_us;
        let recent = self.has_recent_evidence();
        if let Some(waiting) = &mut self.s.queue.waiting {
            waiting.satisfied |= recent && now_us < waiting.until_us;
        }
        if self.s.control.last_sequence == u64::MAX && !self.s.queue.is_empty() {
            // A number never comes back, or an old command could look new.
            self.core.exhausted = true;
            return self.close_input();
        }
        // Every round except the last one removes an entry.
        loop {
            match self.decide(recent) {
                Decision::Idle => return,
                Decision::Dispatch(index) => return self.send(index),
                Decision::Wait => return self.wait_for_evidence(),
                Decision::Reject(index, refusal) => {
                    self.drop_entry(index, refusal);
                    if self.needs_cleanup {
                        return self.close_input();
                    }
                }
            }
        }
    }

    fn decide(&mut self, recent: bool) -> Decision {
        let now_us = self.core.now_us;
        let control = &self.s.control;
        if self.s.queue.is_empty() || control.running.is_some() {
            return Decision::Idle;
        }
        let rate = control.capabilities.as_ref();
        let rate = rate.and_then(|c| dispatch_rate(c.max_event_rate_hz));
        let slot = rate.and_then(|rate| control.pace.earliest_us(rate));
        if slot.is_none_or(|at_us| at_us > now_us) {
            return Decision::Idle;
        }
        if let Err(refusal) = self.admit_entry(0) {
            return Decision::Reject(0, refusal);
        }
        let Some(first) = self.s.queue.get(0) else {
            return Decision::Idle;
        };
        let on_request = self.liveness().is_some_and(Liveness::takes_requests);
        if !first.envelope().starts_effect() || !on_request {
            // Without requests, D3 has asked for everything that can be known.
            return Decision::Dispatch(0);
        }
        let waiting = self.s.queue.waiting;
        let waiting = waiting.filter(|waiting| waiting.input_id == first.input_id);
        let over = waiting.is_some_and(|w| now_us >= w.until_us && !(w.satisfied && recent));
        if over {
            return Decision::Reject(0, Refusal::NoRecentEvidence);
        }
        if recent {
            return Decision::Dispatch(0);
        }
        match self.overtaking() {
            Some(index) => match self.admit_entry(index) {
                Ok(()) => Decision::Dispatch(index),
                Err(refusal) => Decision::Reject(index, refusal),
            },
            None => Decision::Wait,
        }
    }

    /// The command that must not wait behind the first one: the end of something that
    /// is pressed on the phone, or a movement that has to come before that end.
    fn overtaking(&self) -> Option<usize> {
        let queue = &self.s.queue;
        let (end, held) = queue.iter().enumerate().find_map(|(index, entry)| {
            let held = entry.envelope().ends()?;
            self.is_held(held).then_some((index, held))
        })?;
        let Held::Gesture(gesture_id) = held else {
            return Some(end);
        };
        queue.iter().take(end + 1).position(|entry| {
            let envelope = entry.envelope();
            envelope.gesture_id == Some(gesture_id) && !envelope.starts_effect()
        })
    }

    /// The whole check of ADR-0002, point 6 except D4, with the sequence that the
    /// command would get.
    fn admit_entry(&mut self, index: usize) -> Result<(), Refusal> {
        let sequence = self.s.control.last_sequence.saturating_add(1);
        let Some(entry) = self.s.queue.get_mut(index) else {
            return Err(Refusal::GestureEnded);
        };
        entry.command.envelope.sequence = sequence;
        let keys_fit = self.s.control.keys.accepts(&entry.command.envelope.command);
        let admitted = match self.s.queue.get(index) {
            Some(entry) => admit_to(&self.s, entry.envelope(), self.core.now_us),
            None => Err(Refusal::GestureEnded),
        };
        if let Some(entry) = self.s.queue.get_mut(index) {
            entry.command.envelope.sequence = 0;
        }
        admitted?;
        if keys_fit {
            Ok(())
        } else {
            Err(Refusal::GestureEnded)
        }
    }

    /// Records the dispatch, and only then asks for the I/O (spec section 3.8).
    fn send(&mut self, index: usize) {
        let Some(entry) = self.s.queue.remove(index) else {
            return;
        };
        let mut envelope = entry.command.envelope;
        // Only now, after every merging. It is not at the maximum.
        envelope.sequence = self.s.control.last_sequence.saturating_add(1);
        let now_us = self.core.now_us;
        let capabilities = self.s.control.capabilities.as_ref();
        if let Some(rate) = capabilities.and_then(|c| dispatch_rate(c.max_event_rate_hz)) {
            self.s.control.pace.record(now_us, rate);
        }
        self.dispatched(&envelope);
        let identity = envelope.identity();
        self.conclude(entry.input_id, CommandOutcome::Dispatched(identity));
        self.effects.push(Effect::Dispatch(identity));
        self.output.outgoing = Some(Box::new(envelope));
        if index > 0 {
            // A modifier that went up changes what the others mean.
            self.drop_orphans();
        }
    }

    /// The first command waits. It uses the probe that is on its way, or asks for one.
    fn wait_for_evidence(&mut self) {
        let now_us = self.core.now_us;
        let Some(first) = self.s.queue.get(0) else {
            return;
        };
        let deadline_us = first.envelope().deadline_us;
        let wait = Wait {
            input_id: first.input_id,
            until_us: deadline_us.min(now_us.saturating_add(EVIDENCE_WAIT_US)),
            satisfied: false,
        };
        self.s.queue.waiting.get_or_insert(wait);
        if !self.liveness().is_some_and(|l| l.awaits_answer(now_us)) {
            self.request_probe();
            if self.core.exhausted {
                self.close_input();
            }
        }
    }

    /// Closes the gate after the consequences of the event were settled.
    fn close_input(&mut self) {
        self.begin_cleanup();
        self.stop_if_exhausted();
        self.assign_causes();
        self.empty_queue();
    }

    fn liveness(&self) -> Option<&Liveness> {
        self.s.stream.liveness()
    }

    fn has_recent_evidence(&self) -> bool {
        let now_us = self.core.now_us;
        self.liveness()
            .is_some_and(|l| l.has_recent_evidence(now_us))
    }
}
