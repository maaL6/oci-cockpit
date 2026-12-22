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
pub const ANYBODY: &str = "🎁 Anybody can take";
/// The groups shown, in order, and whether they start open.
const GROUPS: [(&str, bool); 5] =
    [(TO_CHECK_KO, true), (IN_PROGRESS, true), (TODO, true), (PAIR_REVIEW, true), (ANYBODY, false)];

const ISSUE_FIELDS: &str = "number title assignees(first: 10) { nodes { login } } \
    projectItems(first: 10) { nodes { id project { number } \
      fieldValueByName(name: \"Status\") { ... on ProjectV2ItemFieldSingleSelectValue { name } } } } \
    linkedBranches(first: 5) { nodes { ref { name } } } \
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
    /// Assigned to nobody.
    pub free: bool,
    pub item_id: Option<String>,
    pub prs: Vec<Pr>,
    /// Branches GitHub shows under "Development".
    pub linked: Vec<String>,
}

impl Ticket {
    /// Among `all`, the branches of this ticket: named `<number>-…`, linked on GitHub, or used by its pull request.
    pub fn own_branches(&self, all: &[String]) -> Vec<String> {
        let prefix = format!("{}-", self.number);
        let known = |b: &String| self.linked.contains(b) || self.prs.iter().any(|p| p.branch == *b);
        all.iter().filter(|b| b.starts_with(&prefix) || known(b)).cloned().collect()
    }

    /// Waiting for someone to take it.
    pub fn can_be_taken(&self) -> bool {
        self.free && self.status.as_deref() == Some(ANYBODY)
    }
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
        free: nodes(&issue["assignees"]).next().is_none(),
        item_id: item.and_then(|i| text(&i["id"])),
        prs: nodes(&issue["closedByPullRequestsReferences"])
            .filter_map(|p| Some(Pr { number: p["number"].as_u64()? as u32, branch: text(&p["headRefName"])? }))
            .collect(),
        linked: nodes(&issue["linkedBranches"]).filter_map(|b| text(&b["ref"]["name"])).collect(),
    })
}

/// The user's open tickets, the ones anybody can take, and every ticket in pair review.
pub fn list_board(r: &dyn Runner) -> Result<Vec<Ticket>, CmdError> {
    let items = format!("nodes {{ content {{ ... on Issue {{ {ISSUE_FIELDS} }} }} }}");
    let query = format!(
        "query Board($mine: String!, $owner: String!, $take: String!, $pair: String!, $project: Int!) {{ viewer {{ login }} \
        search(first: 100, type: ISSUE, query: $mine) {{ nodes {{ ... on Issue {{ {ISSUE_FIELDS} }} }} }} \
        organization(login: $owner) {{ projectV2(number: $project) {{ \
        take: items(first: 100, query: $take) {{ {items} }} pair: items(first: 100, query: $pair) {{ {items} }} }} }} }}"
    );
    let mine = format!("repo:{REPO} is:issue is:open assignee:@me");
    let take = format!("repo:{REPO} is:issue is:open no:assignee status:\"{ANYBODY}\"");
    let pair = format!("repo:{REPO} is:issue is:open status:\"{PAIR_REVIEW}\"");
    let strings = [("mine", mine.as_str()), ("owner", OWNER), ("take", &take), ("pair", &pair)];
    let data = graphql(r, &query, &strings, &[("project", PROJECT)])?;
    let viewer = data["viewer"]["login"].as_str().unwrap_or_default();
    let project = &data["organization"]["projectV2"];
    let on_board = nodes(&project["pair"]).chain(nodes(&project["take"])).map(|item| &item["content"]);
    let mut out: Vec<Ticket> = Vec::new();
    for ticket in nodes(&data["search"]).chain(on_board).filter_map(|i| parse(i, viewer)) {
        if out.iter().all(|t| t.number != ticket.number) {
            out.push(ticket);
        }
    }
    Ok(out)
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

/// Sorts tickets into the groups shown; tickets in any other status are left out.
pub fn sections(tickets: Vec<Ticket>) -> Vec<Section> {
    let mut out: Vec<Section> =
        GROUPS.iter().map(|(s, primary)| Section { status: s.to_string(), primary: *primary, tickets: vec![] }).collect();
    for ticket in tickets {
        if let Some(section) = out.iter_mut().find(|s| Some(&s.status) == ticket.status.as_ref()) {
            section.tickets.push(ticket);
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

/// Takes a ticket that nobody has.
pub fn assign_to_me(r: &dyn Runner, number: u32) -> Result<(), CmdError> {
    run_ok(r, Tool::Gh, &["issue", "edit", &number.to_string(), "-R", REPO, "--add-assignee", "@me"]).map(drop)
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
