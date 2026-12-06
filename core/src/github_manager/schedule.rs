//! Lịch báo cáo chỉ đọc cho những kho đã chọn.

use serde::{Deserialize, Serialize};

use super::RepositoriesOverview;

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct OverviewSchedule {
    pub account: u64,
    pub repositories: Vec<String>,
    pub every_days: u16,
    pub next_at: i64,
    pub last_started_at: Option<i64>,
    pub last_report: Option<RepositoriesOverview>,
    pub status: ScheduleStatus,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ScheduleStatus {
    Waiting,
    Running,
    Succeeded,
    Failed,
    Cancelled,
}

impl OverviewSchedule {
    pub fn new(account: u64, repositories: Vec<String>, every_days: u16, now: i64) -> Option<Self> {
        let schedule = Self {
            account,
            repositories,
            every_days,
            next_at: now.checked_add(i64::from(every_days) * 86_400)?,
            last_started_at: None,
            last_report: None,
            status: ScheduleStatus::Waiting,
        };
        schedule.valid().then_some(schedule)
    }

    pub fn valid(&self) -> bool {
        self.account > 0
            && (1..=365).contains(&self.every_days)
            && self.next_at > 0
            && !self.repositories.is_empty()
            && self.repositories.len() <= 100
            && self.repositories.iter().all(|name| {
                name.split_once('/')
                    .is_some_and(|(owner, repo)| valid_part(owner) && valid_part(repo))
            })
    }

    pub fn claim(&self, now: i64) -> Option<Self> {
        if !self.valid() || now < self.next_at {
            return None;
        }
        let interval = i64::from(self.every_days) * 86_400;
        let periods = now.saturating_sub(self.next_at) / interval + 1;
        let mut next = self.clone();
        next.next_at = self
            .next_at
            .saturating_add(periods.saturating_mul(interval));
        next.last_started_at = Some(now);
        next.status = ScheduleStatus::Running;
        Some(next)
    }
}

fn valid_part(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 100
        && !matches!(value, "." | "..")
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_.-".contains(&byte))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schedule_starts_after_interval_and_does_not_burst_missed_runs() {
        let schedule = OverviewSchedule::new(1, vec!["owner/repo".into()], 7, 1).unwrap();
        assert!(schedule.claim(100).is_none());
        let later = 30 * 86_400;
        let claimed = schedule.claim(later).unwrap();
        assert!(claimed.next_at > later);
        assert!(claimed.next_at - later <= 7 * 86_400);
        assert_eq!(claimed.last_started_at, Some(later));
        assert!(claimed.claim(later).is_none());
    }

    #[test]
    fn rejects_invalid_scope_and_interval() {
        assert!(OverviewSchedule::new(1, vec!["owner/../private".into()], 7, 1).is_none());
        assert!(OverviewSchedule::new(0, vec!["owner/repo".into()], 7, 1).is_none());
        assert!(OverviewSchedule::new(1, vec!["owner/repo".into()], 0, 1).is_none());
    }
}
