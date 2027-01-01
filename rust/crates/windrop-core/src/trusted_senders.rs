// SPDX-License-Identifier: GPL-2.0-only
//! "Always accept" entries. A sender picks its own name and model, so an entry is
//! `name|model|aid:<hash>`: it also names the Apple ID the AirDrop engine verified.
//! Entries saved before that are `name|model`. The first verified sender with that
//! name completes one; until then it accepts nobody.

/// The Apple ID part of an entry, as the engine's `asked` event gives it.
fn is_account(id: &str) -> bool {
    id.strip_prefix("aid:")
        .is_some_and(|h| h.len() == 32 && h.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
}

/// The name and model of an entry, and its Apple ID if it has one.
fn split(entry: &str) -> (&str, Option<&str>) {
    match entry.rsplit_once('|') {
        Some((who, id)) if is_account(id) => (who, Some(id)),
        _ => (entry, None),
    }
}

pub fn has_account(entry: &str) -> bool {
    split(entry).1.is_some()
}

/// The entry for a verified sender. None without a verified Apple ID.
pub fn entry(sender: &str, model: &str, account: Option<&str>) -> Option<String> {
    account.filter(|id| is_account(id)).map(|id| format!("{sender}|{model}|{id}"))
}

/// What to show for an entry.
pub fn label(entry: &str) -> String {
    split(entry).0.replace('|', " · ")
}

/// `removed` was taken off the list, perhaps before `entry` got its Apple ID.
pub fn covers(removed: &str, entry: &str) -> bool {
    removed == entry || (!has_account(removed) && split(entry).0 == removed)
}

#[derive(Debug, PartialEq)]
pub enum Match {
    No,
    Yes,
    /// An older entry matched. Save this list, then accept.
    Complete(Vec<String>),
}

pub fn find(list: &[String], sender: &str, model: &str, account: Option<&str>) -> Match {
    let Some(new) = entry(sender, model, account) else { return Match::No };
    if list.contains(&new) {
        return Match::Yes;
    }
    let who = split(&new).0;
    // An entry that already names an Apple ID never matches by name.
    match list.iter().position(|e| e == who && !has_account(e)) {
        Some(at) => {
            let mut list = list.to_vec();
            list[at] = new;
            Match::Complete(list)
        }
        None => Match::No,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const MINE: &str = "aid:00112233445566778899aabbccddeeff";
    const OTHER: &str = "aid:ffeeddccbbaa99887766554433221100";

    #[test]
    fn a_copied_name_is_not_enough() {
        let list = vec![entry("Ivan's iPhone", "iPhone", Some(MINE)).unwrap()];
        assert_eq!(find(&list, "Ivan's iPhone", "iPhone", Some(MINE)), Match::Yes);
        assert_eq!(find(&list, "Ivan's iPhone", "iPhone", Some(OTHER)), Match::No);
        assert_eq!(find(&list, "Ivan's iPhone", "iPhone", None), Match::No);
        // The entry's own text as a name or model doesn't pass for an older entry.
        let model = format!("iPhone|{MINE}");
        for account in [None, Some(OTHER), Some("aid:short"), Some("")] {
            assert_eq!(find(&list, "Ivan's iPhone", &model, account), Match::No);
        }
    }

    #[test]
    fn an_older_entry_is_completed_once() {
        let old = vec!["Mac|Studio".to_string(), "Ivan's iPhone|iPhone".to_string()];
        assert_eq!(find(&old, "Ivan's iPhone", "iPhone", None), Match::No);
        let Match::Complete(list) = find(&old, "Ivan's iPhone", "iPhone", Some(MINE)) else { panic!() };
        assert_eq!(list, ["Mac|Studio".to_string(), format!("Ivan's iPhone|iPhone|{MINE}")]);
        assert_eq!(find(&list, "Ivan's iPhone", "iPhone", Some(MINE)), Match::Yes);
        assert_eq!(find(&list, "Ivan's iPhone", "iPhone", Some(OTHER)), Match::No);
    }

    #[test]
    fn labels_leave_the_id_out() {
        let new = entry("iPhone", "15 Pro", Some(MINE)).unwrap();
        assert_eq!(label(&new), "iPhone · 15 Pro");
        assert_eq!(label("iPhone|15 Pro"), "iPhone · 15 Pro");
        assert!(covers("iPhone|15 Pro", &new) && covers(&new, &new));
        assert!(!covers("iPhone|14", &new) && !covers(&new, "iPhone|15 Pro"));
    }
}
