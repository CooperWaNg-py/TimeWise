//! Notification engines: warning escalation ladder (FR8, BR9), screen-break
//! prompts (FR9, BR10) and parent-set break reminders that escalate to the
//! parent. Pure state machines; the `Notifier` trait is implemented by the
//! Tauri shell (Unit 3) with OS-native notifications.

use timewise_core::model::{GoalConfig, Thresholds};

pub trait Notifier: Send {
    fn notify(&mut self, title: &str, body: &str);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum WarningTier {
    Nudge,
    Limit,
    Over,
}

/// Fires positively-framed, non-blocking notifications as daily usage crosses
/// goal thresholds. Each tier fires at most once per local day.
pub struct WarningLadder {
    thresholds: Thresholds,
    /// (date, tier) pairs already fired.
    fired: std::collections::HashSet<(String, WarningTier)>,
}

impl WarningLadder {
    pub fn new(thresholds: Thresholds) -> Self {
        WarningLadder { thresholds, fired: std::collections::HashSet::new() }
    }

    /// `date` is the local date string (resets daily), `usage_s` includes the
    /// in-progress session (BR9). No-op without a daily goal.
    pub fn evaluate(
        &mut self,
        date: &str,
        usage_s: i64,
        goal: &GoalConfig,
        notifier: &mut dyn Notifier,
    ) {
        let Some(daily_min) = goal.daily_min else { return };
        let goal_s = (daily_min as i64) * 60;
        if goal_s <= 0 {
            return;
        }
        let pct = usage_s * 100 / goal_s;
        let tiers = [
            (self.thresholds.nudge_pct, WarningTier::Nudge, "Almost there", "Great job staying close to your goal!"),
            (self.thresholds.limit_pct, WarningTier::Limit, "Goal reached", "You've hit your screen time goal for today - nice self-awareness!"),
            (self.thresholds.over_pct, WarningTier::Over, "A little over", "You've been at it a while - maybe take a stretch break?"),
        ];
        for (threshold, tier, title, body) in tiers {
            if pct >= threshold as i64 && self.fired.insert((date.to_string(), tier)) {
                notifier.notify(title, body);
            }
        }
    }
}

/// Continuous usage (BR10): starts at the first tracked tick and survives
/// short gaps; 5+ minutes without a focused window (a real break) ends it.
pub struct Streak {
    reset_gap_s: i64,
    start: Option<i64>,
    last_active: Option<i64>,
}

impl Default for Streak {
    fn default() -> Self {
        Streak { reset_gap_s: 300, start: None, last_active: None }
    }
}

impl Streak {
    /// `in_session` = a window is currently focused (tracked). Returns the
    /// current streak's start while in session; the start value identifies
    /// the streak, so prompts fire at most once per streak.
    pub fn tick(&mut self, now: i64, in_session: bool) -> Option<i64> {
        if in_session {
            self.last_active = Some(now);
            return Some(*self.start.get_or_insert(now));
        }
        if self.last_active.is_some_and(|last| now - last >= self.reset_gap_s) {
            self.start = None;
            self.last_active = None;
        }
        None
    }

    pub fn elapsed(&self, now: i64) -> i64 {
        self.start.map(|s| (now - s).max(0)).unwrap_or(0)
    }
}

/// Suggests a stretch/eye-rest once per streak after `threshold_s` (BR10).
pub struct BreakPrompt {
    threshold_s: i64,
    prompted_streak: Option<i64>,
}

impl BreakPrompt {
    pub fn new(threshold_s: i64) -> Self {
        BreakPrompt { threshold_s, prompted_streak: None }
    }

    pub fn check(&mut self, now: i64, streak_start: i64, notifier: &mut dyn Notifier) {
        if self.prompted_streak != Some(streak_start) && now - streak_start >= self.threshold_s {
            notifier.notify(
                "Time for a quick break?",
                "You've been going for a while - stand up, stretch, rest your eyes!",
            );
            self.prompted_streak = Some(streak_start);
        }
    }
}

/// Follow-ups after the first reminder: the second comes 10 minutes after the
/// first, the third (final) 5 minutes after the second.
pub const REMINDER_FOLLOW_UPS_S: [i64; 2] = [10 * 60, 5 * 60];

/// The final reminder is ignored: tell the parent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Escalation {
    pub continuous_s: i64,
}

/// Parent-set break reminders: after `interval_min` of continuous use, then
/// 10 and 5 minutes later. After the third the child is left alone and the
/// caller escalates to the master. A real break (streak reset) re-arms it.
#[derive(Default)]
pub struct ReminderLadder {
    streak_start: Option<i64>,
    sent: usize,
    last_sent: i64,
}

impl ReminderLadder {
    pub fn check(
        &mut self,
        now: i64,
        streak_start: i64,
        interval_min: u32,
        notifier: &mut dyn Notifier,
    ) -> Option<Escalation> {
        if self.streak_start != Some(streak_start) {
            *self = ReminderLadder { streak_start: Some(streak_start), ..Default::default() };
        }
        // Follow-ups count from when the previous reminder actually fired.
        let due = match self.sent {
            0 => streak_start + interval_min as i64 * 60,
            n if n <= REMINDER_FOLLOW_UPS_S.len() => self.last_sent + REMINDER_FOLLOW_UPS_S[n - 1],
            _ => return None,
        };
        if now < due {
            return None;
        }
        self.sent += 1;
        self.last_sent = now;
        let minutes = (now - streak_start) / 60;
        match self.sent {
            1 => notifier.notify(
                "Time for a break",
                &format!("You've been on the computer for {minutes} minutes. Let's take a break!"),
            ),
            2 => notifier.notify(
                "Friendly reminder",
                &format!("It's been {minutes} minutes now - time to wrap up and rest your eyes."),
            ),
            _ => {
                notifier.notify(
                    "Last reminder",
                    &format!(
                        "{minutes} minutes in a row. Please take a break now - your parent will see that you kept going."
                    ),
                );
                return Some(Escalation { continuous_s: now - streak_start });
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Spy(Vec<(String, String)>);
    impl Notifier for Spy {
        fn notify(&mut self, title: &str, body: &str) {
            self.0.push((title.to_string(), body.to_string()));
        }
    }

    fn goal(min: u32) -> GoalConfig {
        GoalConfig { daily_min: Some(min), weekly_min: None }
    }

    #[test]
    fn br9_tiers_fire_in_order_once_per_day() {
        let mut ladder = WarningLadder::new(Thresholds::default()); // 90/100/110
        let mut spy = Spy::default();
        let g = goal(60); // 3600s

        ladder.evaluate("2026-07-25", 3000, &g, &mut spy); // 83%: nothing
        assert!(spy.0.is_empty());
        ladder.evaluate("2026-07-25", 3300, &g, &mut spy); // 91%: nudge
        assert_eq!(spy.0.len(), 1);
        assert_eq!(spy.0[0].0, "Almost there");
        ladder.evaluate("2026-07-25", 3400, &g, &mut spy); // still nudge tier
        assert_eq!(spy.0.len(), 1);
        ladder.evaluate("2026-07-25", 3650, &g, &mut spy); // 101%: limit
        assert_eq!(spy.0.len(), 2);
        ladder.evaluate("2026-07-25", 4000, &g, &mut spy); // 111%: over
        assert_eq!(spy.0.len(), 3);
        ladder.evaluate("2026-07-25", 5000, &g, &mut spy); // no repeats
        assert_eq!(spy.0.len(), 3);
        // New day: tiers re-arm.
        ladder.evaluate("2026-07-26", 4000, &g, &mut spy);
        assert_eq!(spy.0.len(), 6);
    }

    #[test]
    fn no_daily_goal_no_notifications() {
        let mut ladder = WarningLadder::new(Thresholds::default());
        let mut spy = Spy::default();
        ladder.evaluate("2026-07-25", 999_999, &GoalConfig::default(), &mut spy);
        assert!(spy.0.is_empty());
    }

    #[test]
    fn br10_prompts_after_threshold_and_resets_after_gap() {
        let mut streak = Streak::default();
        let mut bp = BreakPrompt::new(2400); // 40 min
        let mut spy = Spy::default();
        let mut tick = |now: i64, in_session: bool, spy: &mut Spy| {
            if let Some(start) = streak.tick(now, in_session) {
                bp.check(now, start, spy);
            }
        };

        tick(1000, true, &mut spy); // session starts
        tick(1000 + 2399, true, &mut spy);
        assert!(spy.0.is_empty());
        tick(1000 + 2400, true, &mut spy); // threshold reached
        assert_eq!(spy.0.len(), 1);
        tick(1000 + 3000, true, &mut spy); // no repeat while same streak
        assert_eq!(spy.0.len(), 1);

        // Short gap (< 5 min): streak continues, still no re-prompt.
        tick(1000 + 3100, false, &mut spy);
        tick(1000 + 3300, true, &mut spy);
        tick(1000 + 5000, true, &mut spy);
        assert_eq!(spy.0.len(), 1);

        // Long gap: reset; a new streak can prompt again.
        tick(1000 + 5300, false, &mut spy); // inactive since 5300
        tick(1000 + 5601, false, &mut spy); // gap > 300 -> reset
        tick(1000 + 5700, true, &mut spy);
        tick(1000 + 5700 + 2400, true, &mut spy);
        assert_eq!(spy.0.len(), 2);
    }

    #[test]
    fn streak_elapsed_resets_after_long_gap() {
        let mut streak = Streak::default();
        streak.tick(1000, true);
        streak.tick(1200, true);
        streak.tick(1400, false); // 200 s gap: still the same streak
        assert_eq!(streak.elapsed(1400), 400);
        streak.tick(1500, false); // 300 s since last active -> break taken
        assert_eq!(streak.elapsed(1500), 0);
    }

    /// Drive a streak + ladder every 2 s (the tracker tick) and return the
    /// times reminders fired and when the escalation happened.
    fn run_reminders(interval_min: u32, from: i64, to: i64, ladder: &mut ReminderLadder, streak: &mut Streak, spy: &mut Spy) -> Vec<i64> {
        let mut escalations = Vec::new();
        for now in (from..to).step_by(2) {
            if let Some(start) = streak.tick(now, true) {
                if let Some(e) = ladder.check(now, start, interval_min, spy) {
                    escalations.push(now);
                    assert_eq!(e.continuous_s, now - start);
                }
            }
        }
        escalations
    }

    #[test]
    fn reminders_at_n_then_10_then_5_minutes_then_escalate_once() {
        let (mut ladder, mut streak, mut spy) = (ReminderLadder::default(), Streak::default(), Spy::default());
        let t0 = 10_000;
        // 30-minute interval: reminders at 30, 40 and 45 minutes; nothing after.
        let escalations = run_reminders(30, t0, t0 + 120 * 60, &mut ladder, &mut streak, &mut spy);
        assert_eq!(spy.0.iter().map(|(t, _)| t.as_str()).collect::<Vec<_>>(),
                   ["Time for a break", "Friendly reminder", "Last reminder"]);
        assert!(spy.0[0].1.contains("30 minutes"));
        assert!(spy.0[1].1.contains("40 minutes"));
        assert!(spy.0[2].1.contains("45 minutes"));
        assert_eq!(escalations, vec![t0 + 45 * 60]);
    }

    #[test]
    fn break_rearms_reminders() {
        let (mut ladder, mut streak, mut spy) = (ReminderLadder::default(), Streak::default(), Spy::default());
        let t0 = 10_000;
        run_reminders(20, t0, t0 + 25 * 60, &mut ladder, &mut streak, &mut spy);
        assert_eq!(spy.0.len(), 1); // only the first reminder so far
        // 6-minute break, then a fresh streak: the ladder starts over at 20 min.
        streak.tick(t0 + 25 * 60, false);
        streak.tick(t0 + 31 * 60, false);
        let t1 = t0 + 32 * 60;
        let escalations = run_reminders(20, t1, t1 + 60 * 60, &mut ladder, &mut streak, &mut spy);
        assert_eq!(spy.0.len(), 4);
        assert_eq!(spy.0[1].0, "Time for a break");
        assert_eq!(escalations, vec![t1 + 35 * 60]);
    }

    #[test]
    fn late_config_still_spaces_follow_ups() {
        // Reminder interval arrives when the streak is already past N+15:
        // reminders still come 10 and 5 minutes apart, not all at once.
        let (mut ladder, mut spy) = (ReminderLadder::default(), Spy::default());
        let start = 0;
        assert_eq!(ladder.check(60 * 60, start, 20, &mut spy), None);
        assert_eq!(spy.0.len(), 1);
        assert_eq!(ladder.check(60 * 60 + 599, start, 20, &mut spy), None);
        assert_eq!(spy.0.len(), 1);
        assert_eq!(ladder.check(70 * 60, start, 20, &mut spy), None);
        assert_eq!(ladder.check(75 * 60, start, 20, &mut spy), Some(Escalation { continuous_s: 75 * 60 }));
        assert_eq!(spy.0.len(), 3);
    }
}
