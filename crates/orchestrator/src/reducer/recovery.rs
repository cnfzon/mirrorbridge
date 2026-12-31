//! The three ways out of a doubt, and the end of a pending release (ADR-0004, point 5,
//! ADR-0012, ADR-0013 and ADR-0028).
//!
//! Every way has the same end: a release that begins after the evidence, and then a good check
//! that begins after that release ([`Step::nothing_is_left`]). Only an obligation of the same
//! origin needs no check, because the release itself is the evidence.

use mirrorbridge_contracts::{ControlState, RecoveryReason};

use super::{Moment, Step};
use crate::control::{EndReport, RunningCommand};
use crate::effect::{Effect, Report};
use crate::event::{Failure, StateReading};
use crate::recovery::{
    is_original, is_rebuilt, is_target_confirmed_now, must_rebuild, proof, wanted, Clearing,
    Obligation, Path, RecoveryConfirmation, RecoveryQuestion,
};
use crate::state::Doubt;

impl Step<'_> {
    // --- How it begins ------------------------------------------------------

    /// The result of a command is unknown. `longest_us` is what the backend had declared for it.
    pub(super) fn enter_doubt(&mut self, command: RunningCommand, longest_us: Option<u64>) {
        let since_us = self.core.now_us;
        self.core.doubt.get_or_insert(Doubt {
            command,
            since_us,
            limit_us: longest_us.and_then(|longest_us| since_us.checked_add(longest_us)),
            is_end_used: false,
        });
        self.report(Report::UnknownResult);
        if matches!(
            self.s.control.state,
            ControlState::Ready | ControlState::Recovering
        ) && self.s.control.recovery != Some(RecoveryReason::WaitingForUnlock)
        {
            self.s.control.set(
                ControlState::Recovering,
                Some(RecoveryReason::UnknownOperation),
            );
        }
    }

    /// Input was open, so something may be pressed. Its origin has to release it, or the user
    /// has to say that nothing is (ADR-0012). A new connection has pressed nothing, so its own
    /// cleanup never comes here.
    pub(super) fn owe_release(&mut self) {
        let control = &self.s.control;
        // A session that has just begun has no cause yet in its first moment, so it looks open.
        // It has pressed nothing.
        let origin = control.origin().filter(|_| control.epoch > 0);
        if let Some(origin) = origin {
            debug_assert!(self.core.obligation.is_none(), "input was open");
            self.core.obligation.get_or_insert(Obligation {
                origin,
                control_epoch: control.epoch,
            });
        }
    }

    // --- The evidence -------------------------------------------------------

    /// The command whose end can be reported: the one in doubt, or the one that runs. No command
    /// runs while another one is in doubt.
    pub(super) fn heard_command(&mut self) -> Option<&mut RunningCommand> {
        let doubt = self.core.doubt.as_mut().map(|doubt| &mut doubt.command);
        doubt.or(self.s.control.running.as_mut())
    }

    /// The backend said something about the end of that command. While the command runs, this
    /// changes nothing, because its result is still to come.
    pub(super) fn end_reported(&mut self, end: EndReport) {
        if end == EndReport::None {
            return;
        }
        if let Some(command) = self
            .heard_command()
            .filter(|command| command.end != EndReport::Valid)
        {
            command.end = end;
        }
        if self.takes_end() {
            // Whatever the old operation pressed last came before the report, but perhaps after
            // the release that runs or has ended. So another one follows (KI-38), also if only
            // the user can go on after that.
            //
            // A release begins only after the turn that asks for it, and after the turn that
            // brings the result of the command. So in such a turn it has not begun.
            let shows_that = |effect: &Effect| {
                matches!(
                    effect,
                    Effect::Release { .. } | Effect::Report(Report::UnknownResult)
                )
            };
            let is_later = self.s.cleanup.is_calling() && self.effects.iter().any(shows_that);
            self.begin_path_a(is_later);
        }
    }

    /// The same, if the report was here before the unknown result. The backend makes one call at
    /// a time, so a release that waits for its answer began after the command had ended, and
    /// thus after the report.
    pub(super) fn end_was_known(&mut self) {
        if self.takes_end() {
            self.begin_path_a(self.s.cleanup.is_calling());
        }
    }

    /// The end is reported and the result is unknown, for the first time.
    ///
    /// One operation ends once. A backend that says it again and again must not keep the release
    /// going for ever.
    fn takes_end(&mut self) -> bool {
        let doubt = self.core.doubt.as_mut();
        let doubt = doubt.filter(|doubt| doubt.end_reported());
        doubt.is_some_and(|doubt| !std::mem::replace(&mut doubt.is_end_used, true))
    }

    /// Path A needs a release that begins after the report, and then a check. `is_later` says
    /// that the release that runs is such a one, so nobody asks for another.
    fn begin_path_a(&mut self, is_later: bool) {
        let is_original = is_original(self.core, &self.s);
        if !self.is_running() || !is_original || self.s.control.is_dying {
            // A link that fails or ends has only the release that runs.
            if !is_later {
                self.s.cleanup.repeat();
            }
            return;
        }
        if !is_later {
            if let Some(call) = self.s.cleanup.again() {
                self.release(call);
            }
        }
        let control = &mut self.s.control;
        if !control.can_be_checked() {
            return;
        }
        control.need_proof();
        self.withdraw_question();
        let clearing = self.s.recovery.clearing.get_or_insert_default();
        clearing.doubt = Some(Path::ReportedEnd);
        clearing.released_us = None;
    }

    /// Path C: the user answered the question that is open. Nothing ends yet.
    pub(super) fn recovery_confirmed(&mut self, confirmation: &RecoveryConfirmation) {
        // It has its answer, so nobody has to take it back.
        self.s.recovery.question = None;
        let (operation, release) = confirmation.parts();
        self.s.recovery.clearing = Some(Clearing {
            doubt: operation.then_some(Path::User),
            obligation: release,
            released_us: None,
        });
        self.begin_cleanup();
        self.s.control.need_proof();
        if self.s.control.is_ready() {
            self.s.control.set(ControlState::Recovering, None);
        }
    }

    /// The user confirmed the target again, so an older answer was perhaps about another phone.
    pub(super) fn target_confirmed(&mut self) {
        self.s.control.target_confirmed = Some((self.s.stream.epoch, self.s.control.epoch));
        self.withdraw_question();
        self.forget_answer();
    }

    // --- The release --------------------------------------------------------

    /// The newest attempt of this connection released everything.
    pub(super) fn released(&mut self) {
        let origin = self.s.control.origin();
        self.core.obligation.take_if(|obligation| {
            // What another backend presses, this one cannot release.
            origin.is_some_and(|origin| obligation.origin.is_same(origin))
        });
        let now_us = self.core.now_us;
        // What the backend proves stays true, so every release of this connection after it is
        // enough. It is better than what the user says.
        let proof = proof(self.core, &self.s);
        let clearing = &mut self.s.recovery.clearing;
        if let Some(path) = proof {
            clearing.get_or_insert_default().doubt = Some(path);
        }
        if let Some(clearing) = clearing {
            clearing.released_us = Some(now_us);
        }
    }

    /// Without a release, nothing ends. Another one follows only if the user answers a new
    /// question, or on another connection.
    pub(super) fn release_was_refused(&mut self) {
        self.s.recovery.clearing = None;
    }

    // --- The check ----------------------------------------------------------

    /// A check of this connection found everything in order: the health, the abilities, no lock,
    /// and the metrics if they are needed. The caller makes control `Ready` after that, and the
    /// gate still asks every cause.
    pub(super) fn nothing_is_left(&mut self, began_us: u64) {
        let is_later =
            |clearing: &mut Clearing| clearing.released_us.is_some_and(|at_us| began_us >= at_us);
        if self.s.control.locked {
            return;
        }
        let Some(clearing) = self.s.recovery.clearing.take_if(is_later) else {
            return;
        };
        if let Some(path) = clearing.doubt {
            self.core.doubt = None;
            self.report(Report::DoubtEnded(path));
        }
        if clearing.obligation {
            self.core.obligation = None;
            self.report(Report::ReleaseConfirmed);
        }
    }

    /// The first check after the release has answered. If it did not end what the user
    /// confirmed, the answer is used up, and the user is asked again (ADR-0013, point 4).
    pub(super) fn answer_was_used(&mut self) {
        let clearing = self.s.recovery.clearing;
        if clearing.is_some_and(|clearing| clearing.released_us.is_some()) {
            self.forget_answer();
        }
    }

    /// News came during a check after the release, so another check has replaced it, and it can
    /// end nothing. If it failed, it is a failure after the answer like any other one: the next
    /// good check does not make up for it, and the user is asked again.
    pub(super) fn replaced_check_answered(
        &mut self,
        began_us: u64,
        result: Result<&StateReading, &Failure>,
    ) {
        let has_failed = result.map_or(true, |reading| {
            let mode = reading.capabilities.coordinate_mode;
            let metrics = reading.metrics.filter(|_| !reading.are_metrics_late);
            let is_known = metrics.is_some_and(|metrics| metrics.validate().is_ok());
            mode.accepts_absolute() && !mode.accepts_relative() && !is_known
        });
        let clearing = self.s.recovery.clearing;
        let released_us = clearing.and_then(|clearing| clearing.released_us);
        if has_failed && released_us.is_some_and(|at_us| began_us >= at_us) {
            self.forget_answer();
        }
    }

    // --- Consequences -------------------------------------------------------

    /// Takes back what does not hold any more, and asks what has to be asked. The question comes
    /// only in the last moment, so nobody can answer one that no window has shown.
    pub(super) fn advance_recovery(&mut self, moment: Moment) {
        self.check_clearing();
        let wanted = wanted(self.core, &self.s);
        let question = self.s.recovery.question.as_ref();
        if question.map(|question| question.asked) != wanted {
            self.withdraw_question();
        }
        if !moment.is_last || self.s.recovery.question.is_some() {
            return;
        }
        let Some(asked) = wanted else { return };
        if let Some(request_id) = self.next_request_id() {
            let question = RecoveryQuestion { request_id, asked };
            self.s.recovery.question = Some(question);
            self.effects.push(Effect::AskRecovery(question));
        }
    }

    /// The evidence belongs to this connection. What the user said also needs everything that
    /// the question needed.
    fn check_clearing(&mut self) {
        let control = &self.s.control;
        if !self.is_running() || !control.can_be_checked() {
            self.s.recovery.clearing = None;
        } else if self.core.exhausted
            || control.locked
            || !is_target_confirmed_now(&self.s)
            || self.s.stream.liveness().is_none()
        {
            self.forget_answer();
        }
    }

    /// What the backend has proved stays.
    fn forget_answer(&mut self) {
        let clearing = &mut self.s.recovery.clearing;
        if let Some(clearing) = clearing {
            clearing.obligation = false;
            clearing.doubt.take_if(|path| *path == Path::User);
        }
        clearing.take_if(|clearing| clearing.doubt.is_none());
    }

    fn withdraw_question(&mut self) {
        if let Some(question) = self.s.recovery.question.take() {
            self.effects.push(Effect::WithdrawRecovery {
                session_id: self.s.id,
                request_id: question.request_id(),
            });
        }
    }

    /// Path B: gives up the original connection after its time, if a new one proves that the old
    /// operation cannot reach it. The scheduler starts it like every other reconnect, with one
    /// place in the window and one attempt of the budget (ADR-0028).
    ///
    /// Returns whether it did. The caller asks only in the last moment, so an end that is
    /// reported in the same batch comes first.
    pub(super) fn rebuild_for_isolation(&mut self) -> bool {
        if !must_rebuild(self.core, &self.s) {
            return false;
        }
        self.s.control.end_connection();
        self.s.cleanup.connection_lost();
        let reason = RecoveryReason::UnknownOperation;
        self.s.control.set(ControlState::Recovering, Some(reason));
        self.need_attempt(self.core.now_us);
        true
    }

    /// In doubt, a failed release alone does not end the connection (ADR-0004, point 5): the end
    /// of the operation can still be reported, or the user can go on. The new connection of
    /// path B has neither, because it is itself the proof. It fails like any other (ADR-0028).
    pub(super) fn keeps_failed_release(&self) -> bool {
        self.core.doubt.is_some() && !is_rebuilt(self.core, &self.s)
    }
}
