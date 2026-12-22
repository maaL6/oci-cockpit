//! O'Work tickets: GitHub issues and their status on the "DEV OWORK" board, read and written through `gh`.
use crate::runner::{run_ok, CmdError, Runner, Tool};
use serde::Serialize;
use serde_json::Value;

pub const REPO: &str = "owork-oci/owork";
const OWNER: &str = "owork-oci";
const BASE_BRANCH: &str = "dev";
const PROJECT: u64 = 19;

pub const TODO: &str = "▶ Todo";
pub const TO_CHECK_KO: &str = "🥊 To check KO";
pub const IN_PROGRESS: &str = "🏃 In progress";
pub const PAIR_REVIEW: &str = "👤👤 Pair review";
/// The groups that wait for the user, in display order.
const PRIMARY: [&str; 4] = [TO_CHECK_KO, IN_PROGRESS, TODO, PAIR_REVIEW];

const ISSUE_FIELDS: &str = "number title assignees(first: 10) { nodes { login } } \
    projectItems(first: 10) { nodes { id project { number } \
      fieldValueByName(name: \"Status\") { ... on ProjectV2ItemFieldSingleSelectValue { name } } } } \
    closedByPullRequestsReferences(first: 5, includeClosedPrs: false) { nodes { number headRefName } }";

#[derive(Clone, Debug, Serialize)]
pub struct Pr {
    pub number: u32,
    pub branch: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct Ticket {
    pub number: u32,
    pub title: String,
    pub status: Option<String>,
    pub mine: bool,
    pub item_id: Option<String>,
    pub prs: Vec<Pr>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Section {
    pub status: String,
    pub primary: bool,
    pub tickets: Vec<Ticket>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum StatusChange {
    Changed,
    Conflict { current: Option<String> },
}

/// Values travel as GraphQL variables, never inside the query text.
fn graphql(r: &dyn Runner, query: &str, strings: &[(&str, &str)], numbers: &[(&str, u64)]) -> Result<Value, CmdError> {
    let mut args = vec!["api".to_string(), "graphql".into(), "-f".into(), format!("query={query}")];
    for (name, value) in strings {
        args.extend(["-f".into(), format!("{name}={value}")]);
    }
    for (name, value) in numbers {
        args.extend(["-F".into(), format!("{name}={value}")]);
    }
    let text = run_ok(r, Tool::Gh, &args.iter().map(String::as_str).collect::<Vec<_>>())?;
    let json: Value =
        serde_json::from_str(&text).map_err(|e| CmdError::new("gh api graphql", format!("unreadable answer: {e}")))?;
    Ok(json["data"].clone())
}

fn nodes(value: &Value) -> impl Iterator<Item = &Value> {
    value["nodes"].as_array().into_iter().flatten()
}

fn text(value: &Value) -> Option<String> {
    value.as_str().map(str::to_string)
}

fn parse(issue: &Value, viewer: &str) -> Option<Ticket> {
    let item = nodes(&issue["projectItems"]).find(|i| i["project"]["number"] == PROJECT);
    Some(Ticket {
        number: issue["number"].as_u64()? as u32,
        title: text(&issue["title"])?,
        status: item.and_then(|i| text(&i["fieldValueByName"]["name"])),
        mine: nodes(&issue["assignees"]).any(|a| a["login"] == viewer),
        item_id: item.and_then(|i| text(&i["id"])),
        prs: nodes(&issue["closedByPullRequestsReferences"])
            .filter_map(|p| Some(Pr { number: p["number"].as_u64()? as u32, branch: text(&p["headRefName"])? }))
            .collect(),
    })
}

/// The open tickets assigned to the user.
pub fn list_mine(r: &dyn Runner) -> Result<Vec<Ticket>, CmdError> {
    let query = format!(
        "query Mine($q: String!) {{ viewer {{ login }} search(first: 100, type: ISSUE, query: $q) {{ nodes {{ ... on Issue {{ {ISSUE_FIELDS} }} }} }} }}"
    );
    let data = graphql(r, &query, &[("q", &format!("repo:{REPO} is:issue is:open assignee:@me"))], &[])?;
    let viewer = data["viewer"]["login"].as_str().unwrap_or_default();
    Ok(nodes(&data["search"]).filter_map(|i| parse(i, viewer)).collect())
}

pub fn get(r: &dyn Runner, number: u32) -> Result<Ticket, CmdError> {
    let not_found = || CmdError::new(format!("gh issue {number}"), format!("Ticket #{number} not found"));
    let query = format!(
        "query Ticket($owner: String!, $repo: String!, $number: Int!) {{ viewer {{ login }} repository(owner: $owner, name: $repo) {{ issue(number: $number) {{ {ISSUE_FIELDS} }} }} }}"
    );
    let repo = REPO.rsplit('/').next().unwrap_or_default();
    let data = graphql(r, &query, &[("owner", OWNER), ("repo", repo)], &[("number", number.into())]).map_err(|e| {
        if e.message.contains("Could not resolve to an Issue") {
            not_found()
        } else {
            e
        }
    })?;
    parse(&data["repository"]["issue"], data["viewer"]["login"].as_str().unwrap_or_default()).ok_or_else(not_found)
}

/// Groups tickets by status: first the groups that wait for the user, then the others as they come.
pub fn sections(tickets: Vec<Ticket>) -> Vec<Section> {
    let mut out: Vec<Section> =
        PRIMARY.iter().map(|s| Section { status: s.to_string(), primary: true, tickets: vec![] }).collect();
    for ticket in tickets {
        let status = ticket.status.clone().unwrap_or_else(|| "No status".into());
        match out.iter_mut().find(|s| s.status == status) {
            Some(section) => section.tickets.push(ticket),
            None => out.push(Section { status, primary: false, tickets: vec![ticket] }),
        }
    }
    out.retain(|s| !s.tickets.is_empty());
    out
}

struct Board {
    project: String,
    field: String,
    options: Vec<(String, String)>,
}

fn board(r: &dyn Runner) -> Result<Board, CmdError> {
    let query =
        "query Statuses($owner: String!, $project: Int!) { organization(login: $owner) { projectV2(number: $project) { id \
        field(name: \"Status\") { ... on ProjectV2SingleSelectField { id options { id name } } } } } }";
    let data = graphql(r, query, &[("owner", OWNER)], &[("project", PROJECT)])?;
    let project = &data["organization"]["projectV2"];
    let read = || {
        let options = project["field"]["options"].as_array()?;
        Some(Board {
            project: text(&project["id"])?,
            field: text(&project["field"]["id"])?,
            options: options.iter().filter_map(|o| Some((text(&o["id"])?, text(&o["name"])?))).collect(),
        })
    };
    read().ok_or_else(|| CmdError::new("gh project 19", "The status list of the board could not be read"))
}

pub fn status_names(r: &dyn Runner) -> Result<Vec<String>, CmdError> {
    Ok(board(r)?.options.into_iter().map(|(_, name)| name).collect())
}

/// Moves a ticket, unless someone else moved it since `expected` was read. The result is read back.
pub fn set_status(r: &dyn Runner, number: u32, expected: Option<&str>, target: &str) -> Result<StatusChange, CmdError> {
    let fail = |message: String| CmdError::new(format!("status of #{number}"), message);
    let ticket = get(r, number)?;
    if ticket.status.as_deref() != expected {
        return Ok(StatusChange::Conflict { current: ticket.status });
    }
    let item = ticket.item_id.ok_or_else(|| fail("This ticket is not on the DEV OWORK board".into()))?;
    let board = board(r)?;
    let (option, _) =
        board.options.iter().find(|(_, name)| name == target).ok_or_else(|| fail(format!("Unknown status: {target}")))?;
    let query = "mutation SetStatus($project: ID!, $item: ID!, $field: ID!, $option: String!) { updateProjectV2ItemFieldValue(input: \
        { projectId: $project, itemId: $item, fieldId: $field, value: { singleSelectOptionId: $option } }) { projectV2Item { id } } }";
    graphql(r, query, &[("project", &board.project), ("item", &item), ("field", &board.field), ("option", option)], &[])?;
    let after = get(r, number)?.status;
    if after.as_deref() != Some(target) {
        return Err(fail(format!("GitHub still shows {}", after.as_deref().unwrap_or("no status"))));
    }
    Ok(StatusChange::Changed)
}

/// Branches GitHub shows under "Development" on the issue.
pub fn linked_branches(r: &dyn Runner, number: u32) -> Result<Vec<String>, CmdError> {
    let out = run_ok(r, Tool::Gh, &["issue", "develop", "--list", &number.to_string(), "-R", REPO])?;
    Ok(out.lines().filter_map(|l| l.split('\t').next()).map(str::trim).filter(|b| !b.is_empty()).map(String::from).collect())
}

/// Same as "Create a branch" on the issue page: GitHub picks the name and links the branch.
pub fn create_branch(r: &dyn Runner, number: u32) -> Result<String, CmdError> {
    let out = run_ok(r, Tool::Gh, &["issue", "develop", &number.to_string(), "-R", REPO, "--base", BASE_BRANCH])?;
    out.lines()
        .find_map(|l| l.split_once("/tree/"))
        .map(|(_, branch)| branch.trim().to_string())
        .ok_or_else(|| CmdError::new("gh issue develop", format!("no branch name in: {}", out.trim())))
}

#[cfg(test)]
#[path = "tickets_tests.rs"]
pub mod tests;
