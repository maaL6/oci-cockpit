use super::*;
use crate::runner::fake::FakeRunner;

pub fn issue(number: u32, status: Option<&str>, assignee: &str, branch: Option<&str>) -> String {
    let status = status.map_or("null".into(), |s| format!(r#"{{"name":"{s}"}}"#));
    let prs = branch.map_or(String::new(), |b| format!(r#"{{"number":{},"headRefName":"{b}"}}"#, number + 100));
    format!(
        r#"{{"number":{number},"title":"Sample {number}","assignees":{{"nodes":[{{"login":"{assignee}"}}]}},
        "projectItems":{{"nodes":[{{"id":"OTHER","project":{{"number":7}},"fieldValueByName":{{"name":"Elsewhere"}}}},
        {{"id":"ITEM{number}","project":{{"number":19}},"fieldValueByName":{status}}}]}},
        "closedByPullRequestsReferences":{{"nodes":[{prs}]}}}}"#
    )
}

pub fn one(issue: &str) -> String {
    format!(r#"{{"data":{{"viewer":{{"login":"me"}},"repository":{{"issue":{issue}}}}}}}"#)
}

pub const STATUSES: &str = r#"{"data":{"organization":{"projectV2":{"id":"PROJECT","field":{"id":"FIELD","options":[
  {"id":"o1","name":"▶ Todo"},{"id":"o2","name":"🥊 To check KO"},{"id":"o3","name":"🏃 In progress"},
  {"id":"o4","name":"👤👤 Pair review"},{"id":"o5","name":"🔍 To check"}]}}}}}"#;

pub const TICKET: &str = "gh api graphql -f query=query Ticket(";
pub const OPTIONS: &str = "gh api graphql -f query=query Statuses";
pub const SET: &str = "gh api graphql -f query=mutation SetStatus(";

fn mine(issues: &[String]) -> FakeRunner {
    let json = format!(r#"{{"data":{{"viewer":{{"login":"me"}},"search":{{"nodes":[{}]}}}}}}"#, issues.join(","));
    FakeRunner::new().on("gh api graphql -f query=query Mine", 0, &json)
}

#[test]
fn parses_ticket_with_status_and_pr() {
    let r = mine(&[issue(6202, Some("🏃 In progress"), "me", Some("6202-sample"))]);
    let t = list_mine(&r).unwrap().remove(0);
    assert_eq!((t.number, t.title.as_str(), t.status.as_deref()), (6202, "Sample 6202", Some("🏃 In progress")));
    assert_eq!(t.item_id.as_deref(), Some("ITEM6202"));
    assert_eq!((t.prs[0].number, t.prs[0].branch.as_str()), (6302, "6202-sample"));
}

#[test]
fn ticket_outside_project_has_no_status() {
    let json = issue(5, Some("▶ Todo"), "me", None).replace(r#""number":19"#, r#""number":20"#);
    let t = get(&FakeRunner::new().on(TICKET, 0, &one(&json)), 5).unwrap();
    assert_eq!((t.status, t.item_id), (None, None));
}

#[test]
fn mine_is_based_on_viewer_login() {
    let r =
        FakeRunner::new().on(TICKET, 0, &one(&issue(1, None, "me", None))).on(TICKET, 0, &one(&issue(2, None, "other", None)));
    assert!(get(&r, 1).unwrap().mine);
    assert!(!get(&r, 2).unwrap().mine);
}

#[test]
fn unknown_number_is_clear_error() {
    let null = FakeRunner::new().on(TICKET, 0, &one("null"));
    assert_eq!(get(&null, 99).unwrap_err().message, "Ticket #99 not found");
    let gh = FakeRunner::new().on(TICKET, 1, "gh: Could not resolve to an Issue with the number of 99.");
    assert_eq!(get(&gh, 99).unwrap_err().message, "Ticket #99 not found");
}

#[test]
fn sections_order() {
    let r = mine(&[
        issue(1, Some("🎩 PO check"), "me", None),
        issue(2, Some("👤👤 Pair review"), "me", None),
        issue(3, Some("▶ Todo"), "me", None),
        issue(4, Some("🏃 In progress"), "me", None),
        issue(5, Some("🥊 To check KO"), "me", None),
        issue(6, None, "me", None),
    ]);
    let got: Vec<_> = sections(list_mine(&r).unwrap()).into_iter().map(|s| (s.status, s.primary, s.tickets.len())).collect();
    let want = [
        ("🥊 To check KO", true),
        ("🏃 In progress", true),
        ("▶ Todo", true),
        ("👤👤 Pair review", true),
        ("🎩 PO check", false),
        ("No status", false),
    ];
    assert_eq!(got, want.map(|(s, p)| (s.to_string(), p, 1)));
}

#[test]
fn set_status_writes_then_verifies() {
    let r = FakeRunner::new()
        .on(TICKET, 0, &one(&issue(9, Some("▶ Todo"), "me", None)))
        .on(TICKET, 0, &one(&issue(9, Some("🏃 In progress"), "me", None)))
        .on(OPTIONS, 0, STATUSES)
        .on(SET, 0, "{}");
    assert_eq!(set_status(&r, 9, Some("▶ Todo"), "🏃 In progress").unwrap(), StatusChange::Changed);
    let writes: Vec<_> = r.calls().into_iter().filter(|c| c.starts_with(SET)).collect();
    assert_eq!(writes.len(), 1);
    for value in ["project=PROJECT", "item=ITEM9", "field=FIELD", "option=o3"] {
        assert!(writes[0].contains(value), "{value} missing in {}", writes[0]);
    }
}

#[test]
fn set_status_reports_a_write_that_did_not_stick() {
    let r =
        FakeRunner::new().on(TICKET, 0, &one(&issue(9, Some("▶ Todo"), "me", None))).on(OPTIONS, 0, STATUSES).on(SET, 0, "{}");
    assert!(set_status(&r, 9, Some("▶ Todo"), "🏃 In progress").is_err());
}

#[test]
fn set_status_conflict_does_not_write() {
    let r = FakeRunner::new().on(TICKET, 0, &one(&issue(9, Some("🔍 To check"), "me", None))).on(OPTIONS, 0, STATUSES);
    let got = set_status(&r, 9, Some("▶ Todo"), "🏃 In progress").unwrap();
    assert_eq!(got, StatusChange::Conflict { current: Some("🔍 To check".into()) });
    assert!(!r.called("mutation"));
}

#[test]
fn set_status_unknown_target_does_not_write() {
    let r = FakeRunner::new().on(TICKET, 0, &one(&issue(9, Some("▶ Todo"), "me", None))).on(OPTIONS, 0, STATUSES);
    assert!(set_status(&r, 9, Some("▶ Todo"), "Nope").is_err());
    assert!(!r.called("mutation"));
}

#[test]
fn create_branch_reads_name_from_url() {
    let r = FakeRunner::new().on("gh issue develop", 0, "github.com/owork-oci/owork/tree/6400-foo-bar\n");
    assert_eq!(create_branch(&r, 6400).unwrap(), "6400-foo-bar");
    assert_eq!(r.calls(), ["gh issue develop 6400 -R owork-oci/owork --base dev"]);
}

#[test]
fn linked_branches_reads_first_column() {
    let r = FakeRunner::new().on("gh issue develop --list", 0, "6400-foo\thttps://github.com/owork-oci/owork/tree/6400-foo\n");
    assert_eq!(linked_branches(&r, 6400).unwrap(), ["6400-foo"]);
}
