use super::{
    Backing, DatabaseRevision, LINE_LIMIT, Operation, Room, SessionSource, Sources, Transcript,
    Turn, TurnParser, Turns, clean_title, finish_turns, is_conversation_uuid, ordinary,
    sqlite::Database, sqlite::Statement, sqlite::beside,
};
use crate::usage::wsl::RunningDistributions;
use crate::usage::{Config, Session, Tool, shared_model_label};
use chrono::{DateTime, Utc};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ffi::CString;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const USER_INPUT: i64 = 14;
const PLANNER_RESPONSE: i64 = 15;
const REPLY_PREVIEW_UNITS: usize = 8192;
/// Free room for the conversation and its usage after retaining one record's worth of text.
const REPLY_PREVIEW_BYTES: usize = LINE_LIMIT as usize;

/// Finds the database of each Antigravity conversation in the folders of the app, then below the
/// other folders of `roots`.
pub(super) fn add_sources(
    config: &Config,
    roots: &[(Tool, PathBuf)],
    sessions: &[Session],
    sources: &mut Sources,
    running: &RunningDistributions,
    cancelled: &impl Fn() -> bool,
) {
    let mut wanted: HashMap<String, &Session> = sessions
        .iter()
        .filter(|session| session.tool == Tool::Antigravity && is_conversation_uuid(&session.id))
        .map(|session| (format!("{}.db", session.id), session))
        .collect();
    let mut add = |folder: &Path, name: &str, session: &Session| {
        let Some(source) = sources.get_mut(&(Tool::Antigravity, session.id.clone())) else {
            return false;
        };
        source.transcript = transcript(folder, name, session);
        source.transcript.is_some()
    };
    for folder in config.antigravity_conversations(running) {
        if cancelled() || wanted.is_empty() {
            return;
        }
        if let Ok(folder) = folder.canonicalize() {
            wanted.retain(|name, session| !add(&folder, name, session));
        }
    }
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut left = 100_000;
    for (_, root) in roots.iter().filter(|(tool, _)| *tool == Tool::Antigravity) {
        if !running.reaches(root) {
            continue;
        }
        let mut folders = Vec::from_iter(root.canonicalize().map(|root| (root, 0)));
        while let Some((folder, depth)) = folders.pop() {
            for entry in fs::read_dir(&folder).into_iter().flatten().flatten() {
                if left == 0 || wanted.is_empty() || cancelled() || Instant::now() >= deadline {
                    return;
                }
                left -= 1;
                let Ok(meta) = entry.metadata() else { continue };
                let name = entry.file_name();
                if meta.is_dir() && ordinary(&meta) && depth < 32 {
                    folders.push((entry.path(), depth + 1));
                } else if let Some(name) = name.to_str()
                    && let Some(session) = wanted.get(name)
                    && add(&folder, name, session)
                {
                    wanted.remove(name);
                }
            }
        }
    }
}

fn transcript(folder: &Path, name: &str, session: &Session) -> Option<Transcript> {
    let path = folder.join(name);
    let meta = fs::symlink_metadata(&path).ok()?;
    if !meta.is_file() || !ordinary(&meta) {
        return None;
    }
    let path = path.canonicalize().ok()?;
    let wal = fs::metadata(beside(&path, "-wal")).ok();
    Some(Transcript {
        tool: Tool::Antigravity,
        root: folder.to_owned(),
        path,
        modified: meta.modified().ok(),
        len: meta.len(),
        backing: Backing::Antigravity(DatabaseRevision {
            session: session.id.clone(),
            tokens: session.tokens,
            last_active_ms: session.last_active_ms,
            wal: wal.map(|meta| (meta.modified().ok(), meta.len())),
        }),
    })
}

/// Antigravity's list of conversations, beside their folder, and the tables it needs.
pub(super) const LIST: &str = "conversation_summaries.db";
pub(super) const LIST_TABLES: [&str; 2] = ["conversation_summaries", "conversation_parents"];

/// What the list says about these conversations. A backup doesn't know whether one still runs.
pub(super) fn listed(
    db: &Database,
    ids: &BTreeSet<&str>,
    current: bool,
) -> Option<BTreeMap<String, SessionSource>> {
    let [list, _] = LIST_TABLES;
    let columns = [
        "title",
        "preview",
        "agent_name",
        "parent_conversation_id",
        "status",
        "not_fully_idle",
    ];
    let columns = columns.map(|name| db.column(list, name)).join(", ");
    let sql = format!("SELECT {columns} FROM {list} WHERE conversation_id = ?1");
    let mut query = db.prepare(&CString::new(sql).ok()?)?;
    // Older versions have no side questions.
    let mut asides = db.prepare(
        c"SELECT s.raw_summary FROM conversation_parents p JOIN conversation_summaries s ON s.conversation_id = p.parent_id WHERE p.conversation_id = ?1",
    );
    let mut found = BTreeMap::new();
    for &id in ids {
        let mut fact = None;
        let mut complete = query.scan(id, |row| {
            fact = Some(entry(row, id, current));
            true
        });
        // A side question has no entry of its own. It isn't a subagent either.
        if fact.is_none()
            && let Some(asides) = &mut asides
        {
            complete &= asides.scan(id, |row| {
                let title = row.blob(0).and_then(|summary| aside_title(summary, id));
                fact = title.map(|title| SessionSource {
                    title: Some(title),
                    ..SessionSource::default()
                });
                true
            });
        }
        if !complete && !db.found_too_much() {
            return None;
        }
        found.extend(fact.map(|fact| (id.to_owned(), fact)));
    }
    Some(found)
}

fn entry(row: &Statement<'_>, id: &str, current: bool) -> SessionSource {
    let parent = row.text(3).map(str::trim);
    let parent = parent.filter(|parent| !parent.is_empty() && *parent != id);
    let ended = match (row.text(4), row.integer(5)) {
        (Some("CASCADE_RUN_STATUS_IDLE"), Some(0)) => Some(true),
        (Some("CASCADE_RUN_STATUS_RUNNING"), _) => Some(false),
        _ => None,
    };
    SessionSource {
        title: (0..3).find_map(|column| row.text(column).and_then(clean_title)),
        parent: parent.map(str::to_owned),
        ended: ended.filter(|_| current),
        ..SessionSource::default()
    }
}

/// The title of a side question in the summary of the conversation it was asked in.
fn aside_title(summary: &[u8], id: &str) -> Option<String> {
    let mut title = None;
    for note in repeated(summary, 15)? {
        for entry in repeated(note, 18)? {
            let entry = Fields::parse(entry)?;
            if entry.text(1) == id {
                title = clean_title(&entry.text(2));
            }
        }
    }
    title
}

/// Every value of one field of a protobuf message, or `None` for a damaged one.
fn repeated(bytes: &[u8], wanted: u64) -> Option<Vec<&[u8]>> {
    let mut found = Vec::new();
    each_field(bytes, |number, value| {
        if let (true, Value::Bytes(bytes)) = (number == wanted, value) {
            found.push(bytes);
        }
    })?;
    Some(found)
}

/// The first value of each field of a protobuf message, or nothing for a damaged one.
#[derive(Default)]
struct Fields<'a>(BTreeMap<u64, Value<'a>>);

#[derive(Clone, Copy)]
enum Value<'a> {
    Number(u64),
    Bytes(&'a [u8]),
}

fn varint(bytes: &mut &[u8]) -> Option<u64> {
    let mut value = 0;
    for shift in (0..64).step_by(7) {
        let (&byte, rest) = bytes.split_first()?;
        *bytes = rest;
        if shift == 63 && byte > 1 {
            return None;
        }
        value |= u64::from(byte & 0x7f) << shift;
        if byte < 0x80 {
            return Some(value);
        }
    }
    None
}

fn each_field<'a>(mut bytes: &'a [u8], mut field: impl FnMut(u64, Value<'a>)) -> Option<()> {
    while !bytes.is_empty() {
        let tag = varint(&mut bytes)?;
        let number = tag >> 3;
        if !(1..=0x1fff_ffff).contains(&number) {
            return None;
        }
        let value = match tag & 7 {
            0 => Value::Number(varint(&mut bytes)?),
            2 => {
                let length = usize::try_from(varint(&mut bytes)?).ok()?;
                let (value, rest) = bytes.split_at_checked(length)?;
                bytes = rest;
                Value::Bytes(value)
            }
            wire @ (1 | 5) => {
                bytes = bytes.get(if wire == 1 { 8 } else { 4 }..)?;
                continue;
            }
            _ => return None,
        };
        field(number, value);
    }
    Some(())
}

impl<'a> Fields<'a> {
    fn read(bytes: &'a [u8]) -> Self {
        Self::parse(bytes).unwrap_or_default()
    }

    fn parse(bytes: &'a [u8]) -> Option<Self> {
        let mut fields = BTreeMap::new();
        each_field(bytes, |number, value| {
            fields.entry(number).or_insert(value);
        })?;
        Some(Self(fields))
    }

    fn bytes(&self, number: u64) -> Option<&'a [u8]> {
        match self.0.get(&number)? {
            Value::Bytes(bytes) => Some(bytes),
            Value::Number(_) => None,
        }
    }

    fn message(&self, number: u64) -> Self {
        self.bytes(number).map(Self::read).unwrap_or_default()
    }

    fn number(&self, number: u64) -> Option<u64> {
        match self.0.get(&number)? {
            Value::Number(value) => Some(*value).filter(|value| *value < 1 << 53),
            Value::Bytes(_) => None,
        }
    }

    fn count(&self, number: u64) -> u64 {
        self.number(number).unwrap_or(0)
    }

    fn text(&self, number: u64) -> String {
        let text = String::from_utf8_lossy(self.bytes(number).unwrap_or_default());
        text.trim().to_owned()
    }

    fn time(&self) -> Option<DateTime<Utc>> {
        let seconds = self.number(1).filter(|seconds| *seconds > 0)?;
        DateTime::from_timestamp(i64::try_from(seconds).ok()?, self.count(2).try_into().ok()?)
    }
}

/// What someone asked, without what Antigravity and T3 Code put around it.
fn prompt(payload: &Fields) -> String {
    let input = payload.message(19);
    // The first part of the content leaves out the details that follow the request.
    let mut content = input.message(3).text(1);
    if content.is_empty() {
        content = input.text(2);
    }
    let Some(request) = request(&content) else {
        return content;
    };
    without_task_line(request).trim().to_owned()
}

fn request(content: &str) -> Option<&str> {
    const END: &str = "</user_request>";
    let lower = content.to_ascii_lowercase();
    let (start, tag) = lower
        .match_indices("<user_request>")
        .find(|(start, _)| lower[..*start].is_empty() || lower[..*start].ends_with('\n'))?;
    let start = start + tag.len();
    let (length, _) = lower[start..].rmatch_indices(END).find(|(end, _)| {
        let after = lower[start + end + END.len()..].chars().next();
        after.is_none_or(char::is_whitespace)
    })?;
    Some(content[start..start + length].trim_start())
}

/// T3 Code names its task in a line of its own above the request.
fn without_task_line(request: &str) -> &str {
    let Some((line, rest)) = request.split_once('\n') else {
        return request;
    };
    let line = line.trim_end_matches('\r').to_ascii_lowercase();
    let named = line
        .strip_prefix("[t3 ")
        .and_then(|line| line.strip_suffix(']'))
        .filter(|line| !line.contains(']'))
        .and_then(|line| line.split_once("task \""))
        .is_some_and(|(before, name)| {
            !before.ends_with(|ch: char| ch.is_alphanumeric() || ch == '_')
                && name.find('"').is_some_and(|end| end > 0)
        });
    if named { rest } else { request }
}

/// How the reply starts. The rest of a long one is left out.
fn reply_words<'a>(response: &Fields<'a>) -> Option<std::borrow::Cow<'a, str>> {
    [8, 1]
        .into_iter()
        .filter_map(|field| response.bytes(field))
        .map(String::from_utf8_lossy)
        .find(|text| !text.trim().is_empty())
}

fn reply_preview(text: &str, budget: &mut usize) -> Option<String> {
    let text = text.trim();
    let limit = text.floor_char_boundary(*budget);
    let mut units = 0;
    let end = text[..limit]
        .char_indices()
        .find_map(|(position, character)| {
            units += character.len_utf16();
            (units > REPLY_PREVIEW_UNITS).then_some(position)
        })
        .unwrap_or(limit);
    if end == 0 {
        return None;
    }
    let suffix = if end < text.len() && *budget - end >= "…".len() {
        "…"
    } else {
        ""
    };
    *budget -= end + suffix.len();
    Some(format!("{}{suffix}", &text[..end]))
}

/// One answer of a model, as the scanner counts it.
struct Generation {
    response: String,
    step: Option<u64>,
    turn: Turn,
}

fn generation(data: &[u8]) -> Option<Generation> {
    let root = Fields::read(data);
    let model = root.message(1);
    let usage = model.message(4);
    let reasoning = usage.count(9);
    let turn = Turn {
        time: model.message(9).message(4).time(),
        // This name only says who chooses the model.
        model: [model.text(19), model.text(21)]
            .into_iter()
            .find(|name| !name.is_empty() && !name.eq_ignore_ascii_case("gemini-default"))
            .map(|name| shared_model_label(&name).to_owned()),
        input: usage.count(2),
        output: usage.count(3).max(usage.count(10) + reasoning),
        cache_write: usage.count(4),
        cache_read: usage.count(5),
        reasoning,
        ..Turn::default()
    };
    (turn.total() > 0).then(|| Generation {
        response: usage.text(11),
        // Newer versions write a list, which only has one step here.
        step: root
            .number(2)
            .or_else(|| varint(&mut root.bytes(2)?).filter(|step| *step < 1 << 53)),
        turn,
    })
}

/// Each archived conversation requires a full response-ID match in a single live conversation.
pub(crate) fn archive_fork_candidates<'a>(
    config: &Config,
    archived: &[&'a str],
    live: &[&'a str],
    cancelled: &impl Fn() -> bool,
) -> BTreeMap<&'a str, Vec<&'a str>> {
    let folders = config.antigravity_conversations(&RunningDistributions::default());
    let deadline = Instant::now() + Duration::from_secs(2);
    let stop = || cancelled() || Instant::now() >= deadline;
    let mut remaining_bytes = LINE_LIMIT as usize;
    let mut read = |id: &str| {
        if stop() || remaining_bytes == 0 || !is_conversation_uuid(id) {
            return None;
        }
        let name = format!("{id}.db");
        let mut responses = BTreeSet::new();
        let complete = folders.iter().all(|folder| {
            let path = folder.join(&name);
            match fs::symlink_metadata(&path) {
                Ok(meta) if meta.is_file() && ordinary(&meta) => {
                    read_response_ids(&path, &stop, &mut remaining_bytes, &mut responses)
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => true,
                _ => false,
            }
        });
        (complete && !responses.is_empty()).then_some(responses)
    };
    let archived: Vec<_> = archived
        .iter()
        .take_while(|_| !stop())
        .filter_map(|&id| Some((id, read(id)?)))
        .collect();
    if archived.is_empty() {
        return BTreeMap::new();
    }
    let live: Vec<_> = live
        .iter()
        .take_while(|_| !stop())
        .filter_map(|&id| Some((id, read(id)?)))
        .collect();
    archived
        .into_iter()
        .take_while(|_| !stop())
        .filter_map(|(id, responses)| {
            let forks: Vec<_> = live
                .iter()
                .take_while(|_| !stop())
                .filter(|(_, held)| {
                    responses
                        .iter()
                        .all(|response| !stop() && held.contains(response))
                })
                .map(|(fork, _)| *fork)
                .collect();
            (!forks.is_empty()).then_some((id, forks))
        })
        .collect()
}

fn read_response_ids(
    path: &Path,
    stop: &impl Fn() -> bool,
    remaining_bytes: &mut usize,
    responses: &mut BTreeSet<String>,
) -> bool {
    let Some(db) = Database::open(path).filter(Database::begin) else {
        return false;
    };
    let Some(mut rows) =
        db.prepare(c"SELECT CASE WHEN length(data) <= 16777216 THEN data END FROM gen_metadata")
    else {
        return false;
    };
    db.with_progress(stop, || {
        rows.rows(|row| {
            let Some(bytes) = row.blob(0).filter(|_| !stop()) else {
                return false;
            };
            match usage_response_id(bytes) {
                None => return false,
                Some(None) => (),
                Some(Some(response)) if !responses.contains(response) => {
                    let Some(left) =
                        remaining_bytes.checked_sub(response.len() + size_of::<String>())
                    else {
                        return false;
                    };
                    responses.insert(response.to_owned());
                    *remaining_bytes = left;
                }
                Some(Some(_)) => (),
            }
            true
        })
    })
}

/// `None` means the data cannot establish identity. An ordinary row without usage has no ID.
fn usage_response_id(bytes: &[u8]) -> Option<Option<&str>> {
    let event = Fields::parse(bytes)?;
    let Some(model) = event.bytes(1) else {
        return Some(None);
    };
    let Some(usage) = Fields::parse(model)?.bytes(4) else {
        return Some(None);
    };
    let usage = Fields::parse(usage)?;
    if [2, 3, 4, 5, 9, 10]
        .iter()
        .all(|field| usage.count(*field) == 0)
    {
        return Some(None);
    }
    let id = std::str::from_utf8(usage.bytes(11)?).ok()?;
    (!id.trim().is_empty()).then_some(Some(id))
}

/// The generations, and how the steps find them.
#[derive(Default)]
struct Generations {
    all: Vec<Generation>,
    by_index: HashMap<u64, usize>,
    by_response: HashMap<String, usize>,
    /// `None` when several generations name the same step.
    by_step: HashMap<u64, Option<usize>>,
}

impl Generations {
    fn add(&mut self, index: u64, generation: Generation) {
        let next = self.all.len();
        let known = self.by_response.get(&generation.response).copied();
        let place = known.unwrap_or(next);
        self.by_index.insert(index, place);
        if let Some(step) = generation.step {
            self.by_step
                .entry(step)
                .and_modify(|prior| *prior = prior.filter(|prior| *prior == place))
                .or_insert(Some(place));
        }
        if known.is_none() {
            if !generation.response.is_empty() {
                self.by_response.insert(generation.response.clone(), next);
            }
            self.all.push(generation);
        }
    }

    /// The same answer first, then the step the generation names, then the place the step names.
    fn of(&self, response: &str, step: u64, index: Option<u64>) -> Option<usize> {
        self.by_response.get(response).copied().or_else(|| {
            let linked = self.by_step.get(&step).copied().flatten();
            let indexed = index.and_then(|index| self.by_index.get(&index).copied());
            [linked, indexed]
                .into_iter()
                .flatten()
                .find(|place| response.is_empty() || self.all[*place].response.is_empty())
        })
    }
}

enum Event {
    Prompt(String),
    Reply { turn: Turn, said: bool },
}

const UNREADABLE: &str = "Could not read the transcript. Please try again.";

pub(super) fn read_turns(
    source: &Transcript,
    cancelled: impl Fn() -> bool,
) -> Result<Turns, &'static str> {
    let path = source.checked_path().map_err(|_| UNREADABLE)?;
    let changed = fs::symlink_metadata(&path)
        .ok()
        .filter(|meta| meta.is_file() && ordinary(meta))
        .ok_or("Transcript not found on this machine.")?
        .modified();
    let db = Database::open(&path)
        // The tables must show the same moment of a conversation that goes on.
        .filter(Database::begin)
        .ok_or(UNREADABLE)?;
    let room = Room::new();
    let stop = |replies: usize| cancelled() || room.is_full(replies);
    let (events, complete) = db.with_progress(&|| stop(0), || events(&db, changed.ok(), &stop))?;
    room.check()?;
    let mut parser = TurnParser::default();
    let mut rows = Vec::new();
    for event in events {
        match event {
            Event::Prompt(text) => parser.next_prompt = Some(text),
            Event::Reply { turn, said } if said || turn.total() > 0 => {
                parser.push_reply(turn, &mut rows);
            }
            Event::Reply { .. } => (),
        }
    }
    Ok(finish_turns(rows, parser.prompts, complete, false))
}

fn events(
    db: &Database,
    changed: Option<std::time::SystemTime>,
    stop: &impl Fn(usize) -> bool,
) -> Result<(Vec<Event>, bool), &'static str> {
    let has = |name: &str| {
        let mut found = false;
        db.prepare(c"SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1")
            .is_some_and(|mut tables| {
                tables.scan(name, |_| {
                    found = true;
                    true
                })
            })
            .then_some(found)
            .ok_or(UNREADABLE)
    };
    if !has("steps")? {
        return Err("Transcript not found on this machine.");
    }
    let mut started = None;
    if has("trajectory_metadata_blob")?
        && let Some(mut rows) = db.prepare(
            c"SELECT data FROM trajectory_metadata_blob WHERE length(data) <= 16777216 LIMIT 1",
        )
    {
        rows.rows(|row| {
            started = Fields::read(row.blob(0).unwrap_or_default())
                .message(2)
                .time();
            false
        });
    }
    let started = started.or(changed.map(DateTime::from));

    let mut generations = Generations::default();
    let mut complete = true;
    if has("gen_metadata")? {
        let mut rows = db
            .prepare(
                c"SELECT idx, data FROM gen_metadata WHERE length(data) <= 16777216 ORDER BY idx",
            )
            .ok_or(UNREADABLE)?;
        complete &= rows.rows(|row| {
            if let Some(index) = row.integer(0).and_then(|index| index.try_into().ok())
                && let Some(generation) = row.blob(1).and_then(generation)
            {
                generations.add(index, generation);
            }
            !stop(generations.all.len())
        });
    }

    // Older versions keep these details in the step itself.
    let mut steps = db
        .prepare(c"SELECT idx, step_type, step_payload, metadata FROM steps WHERE step_type IN (14, 15) ORDER BY idx")
        .or_else(|| {
            db.prepare(c"SELECT idx, step_type, step_payload, NULL FROM steps WHERE step_type IN (14, 15) ORDER BY idx")
        })
        .ok_or(UNREADABLE)?;
    let mut events = Vec::new();
    // Where the usage of a generation is, and whether that is a reply with words.
    let mut assigned = HashMap::<usize, (usize, bool)>::new();
    let mut oversized = false;
    let mut preview_budget = REPLY_PREVIEW_BYTES;
    complete &= steps.rows(|row| {
        // Without a prompt, its replies would belong to the one before it.
        oversized = [2, 3].iter().any(|column| row.size(*column) > LINE_LIMIT);
        if oversized || stop(events.len() / 2) {
            return false;
        }
        let payload = Fields::read(row.blob(2).unwrap_or_default());
        let details = match row.blob(3) {
            Some(metadata) => Fields::read(metadata),
            None => payload.message(5),
        };
        if row.integer(1) == Some(USER_INPUT) {
            let text = prompt(&payload);
            if !text.is_empty() {
                let start = &text[..text.floor_char_boundary(512)];
                events.push(Event::Prompt(clean_title(start).unwrap_or_default()));
            }
            return true;
        }
        debug_assert_eq!(row.integer(1), Some(PLANNER_RESPONSE));
        let response = payload.message(20);
        let words = reply_words(&response);
        let said = words.is_some();
        let text = words
            .as_deref()
            .and_then(|text| reply_preview(text, &mut preview_budget));
        let time = details.message(1).time();
        let step = row.integer(0).and_then(|step| step.try_into().ok());
        let place = generations.of(
            &details.message(9).text(11),
            step.unwrap_or(u64::MAX),
            details.message(20).number(3),
        );
        let previous = place.and_then(|place| assigned.get(&place).copied());
        let usage = place.filter(|_| previous.is_none_or(|(_, words)| said && !words));
        let turn = if let Some(place) = usage {
            // A step without words can come first. Its usage belongs to the reply.
            if let Some((first, _)) = previous
                && let Event::Reply { turn, .. } = &mut events[first]
            {
                *turn = Turn::default();
            }
            assigned.insert(place, (events.len(), said));
            let turn = generations.all[place].turn.clone();
            Turn {
                time: turn.time.or(time).or(started),
                operation: (!said).then_some(Operation::Usage),
                text,
                ..turn
            }
        } else if said {
            Turn {
                time,
                unavailable: true,
                text,
                ..Turn::default()
            }
        } else {
            return true;
        };
        events.push(Event::Reply { turn, said });
        true
    });
    if oversized {
        return Err(
            "A transcript entry exceeds the 16 MiB limit. Session details cannot be loaded.",
        );
    }
    Ok((events, complete))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transcripts::{TitleCache, sqlite::write_fixture};

    const ID: &str = "4f0c2a7e-6d3b-4b8f-9a51-0c7de2b91f34";

    fn session(id: &str) -> Session {
        Session {
            tool: Tool::Antigravity,
            id: id.to_owned(),
            last_active_ms: None,
            tokens: Default::default(),
            models: Default::default(),
            projects: Default::default(),
            local_cost: Default::default(),
            native_total: None,
            recorded_calls: None,
            metadata: Default::default(),
        }
    }

    fn number(field: u64, value: u64) -> Vec<u8> {
        [encode(field << 3), encode(value)].concat()
    }

    fn encode(mut value: u64) -> Vec<u8> {
        let mut bytes = Vec::new();
        while value >= 0x80 {
            bytes.push(value as u8 | 0x80);
            value >>= 7;
        }
        bytes.push(value as u8);
        bytes
    }

    fn part(field: u64, value: impl AsRef<[u8]>) -> Vec<u8> {
        let value = value.as_ref();
        [
            encode(field << 3 | 2),
            encode(value.len() as u64),
            value.to_vec(),
        ]
        .concat()
    }

    #[test]
    fn the_list_names_conversations_subagents_and_side_questions() {
        let root = tempfile::tempdir().unwrap();
        let config = Config::fixture(root.path());
        let ids = [1, 2, 3, 4, 5].map(|last| format!("{}{last}", &ID[..ID.len() - 1]));
        let [main, sub, runs, aside, unknown] = ids.each_ref().map(String::as_str);
        let title = |id: &str, title: &str| part(18, [part(1, id), part(2, title)].concat());
        let notes = [title("other", "No"), title(aside, " Which shelf? ")].concat();
        let summary = sql(&[number(1, 7), part(15, "\x08\x01"), part(15, notes)].concat());
        let row = |id: &str, values: &str| {
            format!("INSERT INTO conversation_summaries VALUES ('{id}', {values})")
        };
        let rows = [
            "CREATE TABLE conversation_summaries (conversation_id, title, preview, agent_name, parent_conversation_id, status, not_fully_idle INTEGER, raw_summary)".into(),
            "CREATE TABLE conversation_parents (conversation_id, parent_id)".into(),
            row(main, &format!("'Sort the shelves', 'Please', '', '', 'CASCADE_RUN_STATUS_IDLE', 0, {summary}")),
            row(sub, &format!("'', '', 'Labels', '{main}', 'CASCADE_RUN_STATUS_IDLE', 1, NULL")),
            row(runs, "NULL, 'Count the boxes', NULL, NULL, 'CASCADE_RUN_STATUS_RUNNING', 1, NULL"),
            format!("INSERT INTO conversation_parents VALUES ('{aside}', '{main}'), ('{unknown}', '{sub}')"),
        ];
        let folder = &config.antigravity_conversations(&Default::default())[0];
        fs::create_dir_all(folder).unwrap();
        write_fixture(
            &folder.with_file_name(LIST),
            &rows.each_ref().map(String::as_str),
        );
        let keys = ids.iter().map(|id| (Tool::Antigravity, id.clone()));
        let found = TitleCache::default()
            .scan_home(&config, keys, &Default::default(), || false)
            .sources;
        let said = ids.each_ref().map(|id| {
            let source = &found[&(Tool::Antigravity, id.clone())];
            (
                source.title.as_deref(),
                source.parent.as_deref(),
                source.ended,
            )
        });
        let expected = [
            (Some("Sort the shelves"), None, Some(true)),
            (Some("Labels"), Some(main), None),
            (Some("Count the boxes"), None, Some(false)),
            (Some("Which shelf?"), None, None),
            (None, None, None),
        ];
        assert_eq!(said, expected);
        // A damaged summary gives nothing rather than a part of it.
        assert_eq!(aside_title(&part(15, b"\x92\x01\x7f"), aside), None);
    }

    fn time(seconds: u64) -> Vec<u8> {
        number(1, 1_798_000_000 + seconds)
    }

    fn sql(bytes: &[u8]) -> String {
        let hex: String = bytes.iter().map(|byte| format!("{byte:02X}")).collect();
        format!("X'{hex}'")
    }

    fn step(index: u64, kind: i64, payload: &[u8], metadata: &[u8]) -> String {
        let (payload, metadata) = (sql(payload), sql(metadata));
        format!("INSERT INTO steps VALUES ({index}, {kind}, {payload}, {metadata})")
    }

    fn asked(index: u64, text: &str) -> String {
        step(
            index,
            USER_INPUT,
            &part(19, part(3, part(1, text))),
            &part(1, time(index)),
        )
    }

    fn answer(index: u64, text: &str, response: &str) -> String {
        let metadata = [part(1, time(index)), part(9, part(11, response))].concat();
        step(index, PLANNER_RESPONSE, &part(20, part(8, text)), &metadata)
    }

    fn generated(index: u64, response: &str, step: Option<u64>, input: u64) -> String {
        let usage = [
            number(2, input),
            number(3, 7),
            number(5, 40),
            number(9, 5),
            number(10, 6),
            part(11, response),
        ];
        let model = [
            part(4, usage.concat()),
            part(9, part(4, time(100 + index))),
            part(19, "claude-opus-4-7"),
        ];
        let link = step.map(|step| part(2, encode(step))).unwrap_or_default();
        let data = [part(1, model.concat()), link].concat();
        format!("INSERT INTO gen_metadata VALUES ({index}, {})", sql(&data))
    }

    fn read(rows: &[String]) -> Result<Turns, &'static str> {
        let root = tempfile::tempdir().unwrap();
        let config = Config::fixture(root.path());
        let folder = config
            .scanner_home
            .join(".gemini/antigravity-cli/conversations");
        fs::create_dir_all(&folder).unwrap();
        let mut statements = vec![
            "CREATE TABLE steps (idx INTEGER, step_type INTEGER, step_payload BLOB, metadata BLOB)",
            "CREATE TABLE gen_metadata (idx INTEGER, data BLOB)",
        ];
        statements.extend(rows.iter().map(String::as_str));
        write_fixture(&folder.join(format!("{ID}.db")), &statements);
        let session = session(ID);
        let mut titles = TitleCache::default();
        let catalog = titles.scan(&config, std::iter::empty(), &[session], || false);
        let source = &catalog.sources[&(Tool::Antigravity, ID.to_owned())];
        super::super::read_turns(source.transcript.as_ref().unwrap(), || false)
    }

    #[test]
    fn an_antigravity_conversation_opens_with_its_prompts_and_replies() {
        let wrapped = "<USER_REQUEST>\n[t3 run task \"Shelves\" here]\n\nSort the shelves\n\
                       </USER_REQUEST>\n<ADDITIONAL_METADATA>private</ADDITIONAL_METADATA>";
        let turns = read(&[
            asked(0, wrapped),
            // The usage first belongs to a step without words, then to the reply.
            answer(1, "", "one"),
            answer(2, "Done.", "one"),
            answer(3, "One more thing.", "one"),
            asked(4, "And the boxes?"),
            answer(5, "", ""),
            answer(6, "Sorted.", ""),
            generated(0, "one", None, 100),
            generated(1, "one", None, 100),
            generated(2, "", Some(5), 200),
            generated(3, "", Some(6), 300),
        ])
        .unwrap();
        assert!(turns.complete);
        let titles: Vec<_> = turns
            .groups
            .iter()
            .map(|group| group.title.as_deref())
            .collect();
        assert_eq!(titles, [Some("Sort the shelves"), Some("And the boxes?")]);
        let rows: Vec<_> = turns
            .rows
            .iter()
            .map(|row| (row.input, row.output, row.unavailable, row.operation))
            .collect();
        assert_eq!(
            rows,
            [
                (100, 11, false, None),
                (0, 0, true, None),
                (200, 11, false, Some(Operation::Usage)),
                (300, 11, false, None),
            ]
        );
        let texts: Vec<_> = turns.rows.iter().map(|row| row.text.as_deref()).collect();
        let last = Some("Sorted.");
        assert_eq!(texts, [Some("Done."), Some("One more thing."), None, last]);
        let first = &turns.rows[0];
        assert_eq!((first.reasoning, first.total()), (5, 151));
        assert_eq!(first.time.unwrap().timestamp(), 1_798_000_100);
        assert_eq!(
            first.model.as_deref(),
            Some(shared_model_label("claude-opus-4-7"))
        );
    }

    #[test]
    fn a_long_antigravity_reply_keeps_its_start() {
        let turns = read(&[asked(0, "Hello"), answer(1, &"é".repeat(8_200), "")]).unwrap();
        let text = turns.rows[0].text.as_deref().unwrap();
        assert_eq!(text, "é".repeat(8192) + "…");
    }

    #[test]
    fn a_reply_preview_keeps_whole_characters_in_both_limits() {
        let mut budget = REPLY_PREVIEW_BYTES;
        let cases = [
            ("a".repeat(8193), "a".repeat(8192)),
            ("🙂".repeat(4097), "🙂".repeat(4096)),
            ("a".repeat(8191) + "🙂", "a".repeat(8191)),
        ];
        for (input, head) in cases {
            assert_eq!(reply_preview(&input, &mut budget), Some(head + "…"));
        }
        let mut budget = 3;
        assert_eq!(reply_preview("a🙂", &mut budget).as_deref(), Some("a"));
        assert_eq!(budget, 2);
        assert!(reply_preview("🙂", &mut budget).is_none());
    }

    #[test]
    fn damaged_or_too_large_antigravity_records_are_not_guessed() {
        let broken = step(1, PLANNER_RESPONSE, &[0xa2, 0x01, 0x7f, 0x01], &[]);
        let turns = read(&[asked(0, "Hello"), broken]).unwrap();
        assert!(turns.complete && turns.rows.is_empty());
        let large = format!(
            "INSERT INTO steps VALUES (1, 14, zeroblob({}), NULL)",
            LINE_LIMIT + 1
        );
        assert!(read(&[asked(0, "Hello"), large]).is_err_and(|error| error.contains("16 MiB")));
    }

    #[test]
    fn conversations_are_also_found_below_an_added_folder() {
        let root = tempfile::tempdir().unwrap();
        let config = Config::fixture(root.path());
        let below = root.path().join("added/2026/december");
        fs::create_dir_all(&below).unwrap();
        fs::write(below.join(format!("{ID}.db")), "").unwrap();
        let sessions = [ID, "../outside"].map(session);
        let mut sources: Sources = sessions
            .iter()
            .map(|session| ((session.tool, session.id.clone()), SessionSource::default()))
            .collect();
        let roots = [(Tool::Antigravity, root.path().join("added"))];
        add_sources(
            &config,
            &roots,
            &sessions,
            &mut sources,
            &Default::default(),
            &|| false,
        );
        let found = |id: &str| {
            sources[&(Tool::Antigravity, id.to_owned())]
                .transcript
                .is_some()
        };
        assert!(found(ID) && !found("../outside"));
    }
}
