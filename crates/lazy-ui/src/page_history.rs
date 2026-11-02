//! The words and grouping of a page's history (D42, task 8.4): versions listed under the day they
//! were kept, each saying what it was kept for.

use jiff::civil::Date;
use jiff::tz::TimeZone;
use lazy_protocol::{PageVersionReason, PageVersionSummary};

use crate::time_fmt::{day_label, to_zoned};

/// The versions of one day, as positions in the list they came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DayGroup {
    /// `Today`, `Yesterday`, or the date.
    pub label: String,
    pub rows: Vec<usize>,
}

/// Groups a list that is newest first under the day each was kept, in the person's time zone.
/// Days come out newest first too.
pub fn group_by_day(
    versions: &[PageVersionSummary],
    zone: &TimeZone,
    today: Date,
) -> Vec<DayGroup> {
    let mut groups: Vec<(Date, DayGroup)> = Vec::new();
    for (index, version) in versions.iter().enumerate() {
        let day = to_zoned(version.created_at, zone).date();
        match groups.last_mut() {
            Some((last, group)) if *last == day => group.rows.push(index),
            _ => groups.push((
                day,
                DayGroup {
                    label: day_label(day, today),
                    rows: vec![index],
                },
            )),
        }
    }
    groups.into_iter().map(|(_, group)| group).collect()
}

/// What a version was kept for, in a few words.
pub fn reason_label(reason: PageVersionReason) -> &'static str {
    match reason {
        PageVersionReason::Autosave => "Edited",
        PageVersionReason::PreRestore => "Saved before a restore",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lazy_domain::{PageId, PageVersionId, Timestamp, UserId};

    fn version(minutes_before_noon: i64) -> PageVersionSummary {
        // 12:00 UTC on 2026-11-02, minus the given minutes.
        let noon = time::macros::datetime!(2026-11-02 12:00 UTC);
        PageVersionSummary {
            id: PageVersionId::generate(),
            page_id: PageId::generate(),
            user_id: UserId::generate(),
            title: "T".into(),
            revision: 1,
            reason: PageVersionReason::Autosave,
            created_at: Timestamp::from_offset_date_time(
                noon - time::Duration::minutes(minutes_before_noon),
            ),
        }
    }

    #[test]
    fn versions_group_under_their_day_newest_first() {
        let today = jiff::civil::date(2026, 11, 2);
        // Today at 12:00 and 11:00, yesterday at 12:00 minus a day, and a week ago.
        let list = vec![
            version(0),
            version(60),
            version(24 * 60),
            version(7 * 24 * 60),
        ];
        let groups = group_by_day(&list, &TimeZone::UTC, today);
        assert_eq!(
            groups,
            [
                DayGroup {
                    label: "Today".into(),
                    rows: vec![0, 1]
                },
                DayGroup {
                    label: "Yesterday".into(),
                    rows: vec![2]
                },
                DayGroup {
                    label: "Monday, October 26".into(),
                    rows: vec![3]
                },
            ]
        );
    }

    #[test]
    fn the_day_follows_the_persons_time_zone() {
        // 23:30 on the 1st in UTC is already the 2nd in Tokyo.
        let late = PageVersionSummary {
            created_at: Timestamp::from_offset_date_time(time::macros::datetime!(
                2026-11-01 23:30 UTC
            )),
            ..version(0)
        };
        let tokyo = TimeZone::get("Asia/Tokyo").unwrap();
        let today = jiff::civil::date(2026, 11, 2);
        assert_eq!(
            group_by_day(std::slice::from_ref(&late), &tokyo, today)[0].label,
            "Today"
        );
        assert_eq!(
            group_by_day(&[late], &TimeZone::UTC, today)[0].label,
            "Yesterday"
        );
    }

    #[test]
    fn an_empty_list_has_no_groups_and_reasons_have_words() {
        assert!(group_by_day(&[], &TimeZone::UTC, jiff::civil::date(2026, 11, 2)).is_empty());
        assert_eq!(reason_label(PageVersionReason::Autosave), "Edited");
        assert_eq!(
            reason_label(PageVersionReason::PreRestore),
            "Saved before a restore"
        );
    }
}
