use chrono::{DateTime, Utc};
use quick_xml::{Reader, events::Event};

use super::{Amount, Error, Reading, meter, person, plan_name, quota};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Label {
    Hourly,
    Session,
    Weekly,
    Monthly,
    Free,
    Wallet,
}

impl Label {
    fn parse(text: &str, heading: bool) -> Option<Self> {
        match text {
            "Hourly usage" => Some(Self::Hourly),
            "Session usage" => Some(Self::Session),
            "Weekly usage" => Some(Self::Weekly),
            "Monthly usage" => Some(Self::Monthly),
            "Free usage" => Some(Self::Free),
            "Usage credits" if heading => Some(Self::Wallet),
            _ => None,
        }
    }

    fn group(self) -> usize {
        match self {
            Self::Hourly | Self::Session => 0,
            Self::Weekly => 1,
            Self::Monthly | Self::Free => 2,
            Self::Wallet => 3,
        }
    }

    fn scope(self) -> &'static str {
        match self {
            Self::Hourly => "Hourly",
            Self::Session => "5-hour",
            Self::Weekly => "Weekly",
            Self::Monthly => "Monthly",
            Self::Free => "Free usage",
            Self::Wallet => "Credit balance",
        }
    }
}

struct Block {
    label: Label,
    start: u64,
    percent: Option<f64>,
    width: Option<f64>,
    reset: Option<DateTime<Utc>>,
    used_and_limit: Option<(f64, f64)>,
    balance: Option<f64>,
    wallet_spent: Option<f64>,
    reading_wallet_spend: bool,
    wallet_spend_span: bool,
    first_wallet_value: bool,
}

impl Block {
    fn new(label: Label, start: u64) -> Self {
        Self {
            label,
            start,
            percent: None,
            width: None,
            reset: None,
            used_and_limit: None,
            balance: None,
            wallet_spent: None,
            reading_wallet_spend: false,
            wallet_spend_span: false,
            first_wallet_value: true,
        }
    }

    fn text(&mut self, text: &str, span: bool, heading: bool) {
        if self.label == Label::Wallet {
            if heading {
                return;
            }
            let first = std::mem::take(&mut self.first_wallet_value);
            let spending = std::mem::take(&mut self.reading_wallet_spend);
            if !span {
                return;
            }
            if text == "Monthly credits used" {
                self.reading_wallet_spend = true;
                self.wallet_spend_span = false;
            } else if let Some(amount) = dollars(text) {
                if spending {
                    self.wallet_spent.get_or_insert(amount);
                } else if first {
                    self.balance.get_or_insert(amount);
                }
            }
        } else if let Some(amounts) = text
            .strip_suffix(" used")
            .and_then(|body| body.split_once(" of "))
            && let (Some(used), Some(limit)) = (dollars(amounts.0), dollars(amounts.1))
            && limit > 0.0
        {
            self.used_and_limit.get_or_insert((used, limit));
        } else if let Some((amount, unit)) = text.split_once('%')
            && unit.trim() == "used"
            && let Some(percent) = percent(amount)
        {
            self.percent.get_or_insert(percent);
        }
    }

    fn rows(self) -> Vec<Reading> {
        if self.label == Label::Wallet {
            return [
                (self.label.scope(), self.balance, false),
                ("Monthly credits used", self.wallet_spent, true),
            ]
            .into_iter()
            .filter_map(|(label, amount, spent)| {
                let (currency, total) = ("USD".into(), format!("{:.2}", amount?));
                let amount = if spent {
                    Amount::Spent { currency, total }
                } else {
                    Amount::Balance { currency, total }
                };
                Some(meter(label, amount, None))
            })
            .collect();
        }
        let label = self.label.scope();
        let row = if let Some((used, limit)) = self.used_and_limit {
            quota(label, used, limit, self.reset, "USD").ok()
        } else {
            self.percent
                .or(self.width)
                .map(|used| meter(label, Amount::Used(used), self.reset))
        };
        row.into_iter().collect()
    }
}

/// The address in the head of the page.
pub(in crate::windows::tool_limits::web) fn ollama_name(html: &str) -> Option<String> {
    let html = remove_raw_text(html);
    let (_, rest) = html.split_once("id=\"header-email\"")?;
    let (_, rest) = rest.split_once('>')?;
    let (address, _) = rest.split_once('<')?;
    let address = address.trim().to_lowercase();
    person(&address.into()).filter(|address| address.contains('@'))
}

/// The plan stands in a badge beside the heading of the usage.
pub(in crate::windows::tool_limits::web) fn ollama_plan(html: &str) -> Option<String> {
    let badge = |rest: &str| {
        let rest = rest.trim_start();
        let rest = match rest.strip_prefix("</span") {
            Some(rest) => rest.split_once('>')?.1.trim_start(),
            None => rest,
        };
        let (_, rest) = rest.strip_prefix("<span")?.split_once('>')?;
        plan_name(rest.split_once("</span")?.0.trim())
    };
    let html = remove_raw_text(html);
    let headings = ["Included usage", "Cloud Usage", "Usage credits"];
    let mut found = headings
        .iter()
        .flat_map(|heading| html.split(heading).skip(1));
    found.find_map(badge)
}

pub(in crate::windows::tool_limits::web) fn ollama(html: &str) -> Result<Vec<Reading>, Error> {
    let clean = remove_raw_text(html)
        .replace("&nbsp;", " ")
        .replace("&#160;", " ");
    let mut reader = Reader::from_str(&clean);
    reader.config_mut().check_end_names = false;
    reader.config_mut().allow_unmatched_ends = true;
    reader.config_mut().trim_text(true);
    let mut groups: [Vec<Reading>; 4] = Default::default();
    let mut block: Option<Block> = None;
    let finish = |block: Option<Block>, groups: &mut [Vec<Reading>; 4]| {
        if let Some(block) = block {
            let group = &mut groups[block.label.group()];
            if group.is_empty() {
                *group = block.rows();
            }
        }
    };
    let mut heading = false;
    let mut span = false;
    loop {
        let event = reader.read_event().map_err(|_| Error::Invalid)?;
        let empty = matches!(&event, Event::Empty(_));
        let at = reader.buffer_position();
        if block
            .as_ref()
            .is_some_and(|block| at.saturating_sub(block.start) > 4_000)
        {
            finish(block.take(), &mut groups);
        }
        match event {
            Event::Eof => break,
            Event::Start(tag) | Event::Empty(tag) => {
                let name = tag.name();
                if is_heading(name.as_ref()) {
                    heading = true;
                    finish(block.take(), &mut groups);
                }
                span = name.as_ref().eq_ignore_ascii_case(b"span");
                if let Some(block) = block.as_mut() {
                    if !heading && block.label == Label::Wallet {
                        if span && !empty && block.reading_wallet_spend {
                            block.wallet_spend_span = true;
                        } else {
                            block.reading_wallet_spend = false;
                        }
                        if !span && !name.as_ref().eq_ignore_ascii_case(b"div") {
                            block.first_wallet_value = false;
                        }
                    }
                    for property in tag.attributes().flatten() {
                        let key = property.key.as_ref();
                        let Ok(value) = std::str::from_utf8(&property.value) else {
                            continue;
                        };
                        if key.eq_ignore_ascii_case(b"data-time")
                            && let Ok(reset) = DateTime::parse_from_rfc3339(value)
                        {
                            block.reset.get_or_insert(reset.with_timezone(&Utc));
                        } else if key.eq_ignore_ascii_case(b"style")
                            && let Some(width) = value
                                .split(';')
                                .filter_map(|pair| pair.split_once(':'))
                                .find(|(name, _)| name.trim().eq_ignore_ascii_case("width"))
                                .and_then(|(_, value)| value.trim().strip_suffix('%'))
                                .and_then(percent)
                        {
                            block.width.get_or_insert(width);
                        }
                    }
                }
            }
            Event::End(tag) => {
                let name = tag.name();
                if is_heading(name.as_ref()) {
                    heading = false;
                } else if name.as_ref().eq_ignore_ascii_case(b"section") {
                    finish(block.take(), &mut groups);
                } else {
                    let ending_span = name.as_ref().eq_ignore_ascii_case(b"span");
                    if ending_span {
                        span = false;
                    }
                    if !heading
                        && let Some(wallet) =
                            block.as_mut().filter(|block| block.label == Label::Wallet)
                    {
                        if !ending_span || wallet.wallet_spend_span {
                            wallet.reading_wallet_spend = false;
                            wallet.wallet_spend_span = false;
                        }
                        if ending_span {
                            wallet.first_wallet_value = false;
                        }
                    }
                }
            }
            Event::Text(text) => {
                let value = text.decode().map_err(|_| Error::Invalid)?;
                if let Some(label) = Label::parse(value.trim(), heading) {
                    if block.as_ref().is_none_or(|block| block.label != label) {
                        finish(block.take(), &mut groups);
                        block = Some(Block::new(label, at));
                    }
                } else if let Some(block) = block.as_mut() {
                    block.text(value.trim(), span, heading);
                }
            }
            _ => (),
        }
    }
    finish(block.take(), &mut groups);
    Ok(groups.into_iter().flatten().collect())
}

fn is_heading(tag: &[u8]) -> bool {
    tag.len() == 2 && tag[0].eq_ignore_ascii_case(&b'h') && (b'1'..=b'6').contains(&tag[1])
}

fn remove_raw_text(html: &str) -> String {
    let lower = html.to_ascii_lowercase();
    let mut output = String::new();
    let mut start = 0;
    while let Some((offset, end_tag)) = [
        ("<script", "</script>"),
        ("<style", "</style>"),
        ("<!--", "-->"),
    ]
    .into_iter()
    .filter_map(|(tag, end)| lower[start..].find(tag).map(|offset| (offset, end)))
    .min_by_key(|&(offset, _)| offset)
    {
        let at = start + offset;
        output.push_str(&html[start..at]);
        let Some(end) = lower[at..].find(end_tag) else {
            return output;
        };
        start = at + end + end_tag.len();
    }
    output.push_str(&html[start..]);
    output
}

fn dollars(value: &str) -> Option<f64> {
    let raw = value.strip_prefix('$')?;
    let (whole, fraction) = raw.split_once('.').unwrap_or((raw, ""));
    if fraction.contains(',') {
        return None;
    }
    if whole.contains(',') {
        let mut groups = whole.split(',');
        if !(1..=3).contains(&groups.next()?.len()) || groups.any(|group| group.len() != 3) {
            return None;
        }
    }
    let amount = raw.replace(',', "");
    digits(&amount)
}

fn percent(value: &str) -> Option<f64> {
    digits(value.trim()).filter(|&amount| amount <= 100.0)
}

fn digits(value: &str) -> Option<f64> {
    let parts = |part: &str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
    if value.len() > 24
        || !value.split_once('.').map_or_else(
            || parts(value),
            |(whole, fraction)| parts(whole) && parts(fraction),
        )
    {
        return None;
    }
    value.parse().ok()
}
