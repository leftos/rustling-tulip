//! The Claude models' API list prices and context windows, for the
//! Dashboard's cost and context figures.
//!
//! The prices and their model matching are copied from ops-tower's
//! `src/costs/transcripts.rs`, which took them from Anthropic's model table in
//! the bundled claude-api skill (cached 2026-10-06), with the cache-write
//! multipliers of that skill's `shared/prompt-caching.md`. The context windows
//! are a rule over the model id ([`context_window`]), from Anthropic's model
//! table and Claude Code's model configuration page.

use crate::activity::{is_date, is_digits};

/// The model families a `claude-` model whose id is not in [`MODEL_RATES`]
/// is priced by: the family's first row.
const FAMILIES: [&str; 5] = ["fable", "mythos", "opus", "sonnet", "haiku"];

/// What a 5-minute cache write costs, as a multiple of the input price.
const CACHE_WRITE_5M: f64 = 1.25;
/// What a 1-hour cache write costs, as a multiple of the input price.
const CACHE_WRITE_1H: f64 = 2.0;

/// One model's API list prices in US dollars per million tokens.
#[derive(Clone, Copy, Debug, PartialEq)]
struct ModelRates {
    id: &'static str,
    input: f64,
    output: f64,
    cache_read: f64,
}

/// The Claude models' API list prices. Each family's first row prices a
/// model of that family no row names.
const MODEL_RATES: [ModelRates; 14] = [
    rates("claude-fable-5-1", 10.0, 50.0, 0.25),
    rates("claude-mythos-5-1", 10.0, 50.0, 0.25),
    rates("claude-fable-5", 10.0, 50.0, 1.00),
    rates("claude-mythos-5", 10.0, 50.0, 1.00),
    rates("claude-opus-5-5", 4.0, 20.0, 0.20),
    rates("claude-opus-5", 5.0, 25.0, 0.50),
    rates("claude-opus-4-8", 5.0, 25.0, 0.50),
    rates("claude-opus-4-7", 5.0, 25.0, 0.50),
    rates("claude-opus-4-6", 5.0, 25.0, 0.50),
    rates("claude-sonnet-5-5", 2.0, 10.0, 0.20),
    rates("claude-sonnet-5", 2.0, 10.0, 0.20),
    rates("claude-sonnet-4-6", 3.0, 15.0, 0.30),
    rates("claude-haiku-5-5", 0.10, 0.50, 0.01),
    rates("claude-haiku-4-5", 1.0, 5.0, 0.10),
];

const fn rates(id: &'static str, input: f64, output: f64, cache_read: f64) -> ModelRates {
    ModelRates {
        id,
        input,
        output,
        cache_read,
    }
}

/// The context window of the current models, in tokens.
const LARGE_WINDOW: u64 = 1_000_000;
/// The context window of the older models, in tokens.
const SMALL_WINDOW: u64 = 200_000;
/// What ends the id of a model run at [`LARGE_WINDOW`] by choice.
const LARGE_WINDOW_SUFFIX: &str = "[1m]";

/// One message's token usage, as its `message.usage` gives it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Usage {
    pub(crate) input: u64,
    pub(crate) output: u64,
    pub(crate) cache_read: u64,
    pub(crate) cache_creation: u64,
    /// The cache writes split into (5-minute, 1-hour) tokens, when the usage
    /// carries the split.
    pub(crate) cache_split: Option<(u64, u64)>,
}

impl Usage {
    /// The tokens the model read: input, cache writes and cache reads.
    pub(crate) fn tokens_in(&self) -> u64 {
        self.input
            .saturating_add(self.cache_creation)
            .saturating_add(self.cache_read)
    }

    /// Each field's larger value of `self` and `other`.
    pub(crate) fn largest(self, other: Self) -> Self {
        let cache_split = match (self.cache_split, other.cache_split) {
            (Some(mine), Some(theirs)) => Some((mine.0.max(theirs.0), mine.1.max(theirs.1))),
            (mine, theirs) => mine.or(theirs),
        };
        Self {
            input: self.input.max(other.input),
            output: self.output.max(other.output),
            cache_read: self.cache_read.max(other.cache_read),
            cache_creation: self.cache_creation.max(other.cache_creation),
            cache_split,
        }
    }
}

/// What a message of `model` with `usage` costs, in US dollars at its
/// model's list prices; `None` for a model [`rates_of`] does not price. A
/// usage without the cache writes' split counts all of them at the 5-minute
/// rate.
#[expect(
    clippy::cast_precision_loss,
    reason = "token counts stay far below 2^52, where f64 starts to lose whole numbers"
)]
pub(crate) fn cost_usd(model: &str, usage: &Usage) -> Option<f64> {
    let rates = rates_of(model)?;
    let tokens = |count: u64| count as f64;
    let (five_minute, one_hour) = usage.cache_split.unwrap_or((usage.cache_creation, 0));
    let per_million = tokens(usage.input) * rates.input
        + tokens(usage.output) * rates.output
        + tokens(five_minute) * CACHE_WRITE_5M * rates.input
        + tokens(one_hour) * CACHE_WRITE_1H * rates.input
        + tokens(usage.cache_read) * rates.cache_read;
    Some(per_million / 1_000_000.0)
}

/// The context window of `model`, in tokens, by its family and version;
/// `None` for a model whose window is not known. Opus 4.6 and Sonnet 4.6 are
/// among those: they run at 200k or at 1M, which the id a transcript records
/// does not say. A `[1m]` suffix does say it, for any Claude model.
pub(crate) fn context_window(model: &str) -> Option<u64> {
    if matches!(model, "deepseek-flash" | "deepseek-pro") {
        return Some(LARGE_WINDOW);
    }
    let id = model.strip_prefix("claude-")?;
    if id.ends_with(LARGE_WINDOW_SUFFIX) {
        return Some(LARGE_WINDOW);
    }
    let (family, version) = family_and_version(id)?;
    let (small_through, large_from) = match family {
        "fable" | "mythos" => (None, (0, 0)),
        "opus" => (Some((4, 5)), (4, 7)),
        "sonnet" => (None, (5, 0)),
        "haiku" => (Some((4, 5)), (5, 5)),
        _ => return None,
    };
    if version >= large_from {
        return Some(LARGE_WINDOW);
    }
    small_through
        .is_some_and(|last| version <= last)
        .then_some(SMALL_WINDOW)
}

/// The family and the (major, minor) version of `id`, a model id without its
/// `claude-`: `{family}-{major}`, then optionally `-{minor}`, a `-` and an
/// 8-digit date, and an `@` or `[` suffix. A missing minor is 0; `None` for
/// an id of any other shape.
fn family_and_version(id: &str) -> Option<(&str, (u32, u32))> {
    let named = id.split(['@', '[']).next()?;
    let parts: Vec<&str> = named.split('-').collect();
    let (family, major, minor) = match parts.as_slice() {
        [family, major] => (*family, *major, "0"),
        [family, major, date] if is_date(date) => (*family, *major, "0"),
        [family, major, minor] => (*family, *major, *minor),
        [family, major, minor, date] if is_date(date) => (*family, *major, *minor),
        _ => return None,
    };
    Some((family, (version_number(major)?, version_number(minor)?)))
}

/// A version segment's number; `None` for a date or anything but digits.
fn version_number(segment: &str) -> Option<u32> {
    if is_date(segment) || !is_digits(segment) {
        return None;
    }
    segment.parse().ok()
}

/// The percent of a `window`-token context window that `tokens` fill, as a
/// whole percent rounded half up and capped at 100; a window of 0 tokens
/// reads 100.
pub(crate) fn context_percent(tokens: u64, window: u64) -> u8 {
    if window == 0 {
        return 100;
    }
    let percent = tokens.saturating_mul(100).saturating_add(window / 2) / window;
    u8::try_from(percent.min(100)).unwrap_or(100)
}

/// The list prices of `model`: the longest [`MODEL_RATES`] id that names it
/// ([`names`]); else, for a `claude-` model one of whose `-` segments is a
/// family in [`FAMILIES`], that family's first row; else `None` (a `DeepSeek`
/// model, `<synthetic>`).
fn rates_of(model: &str) -> Option<ModelRates> {
    let named = MODEL_RATES
        .iter()
        .filter(|rates| names(model, rates.id))
        .max_by_key(|rates| rates.id.len());
    if let Some(rates) = named {
        return Some(*rates);
    }
    let family = model
        .strip_prefix("claude-")?
        .split(['-', '[', '@'])
        .find(|segment| FAMILIES.contains(segment))?;
    MODEL_RATES
        .iter()
        .find(|rates| rates.id.split('-').nth(1) == Some(family))
        .copied()
}

/// Whether `id` names `model`: `model` is `id`, or `id` followed by a `[` (a
/// context-window suffix such as `[1m]`), an `@` or a `-` and an 8-digit
/// date; so `claude-opus-5` names neither `claude-opus-5-5` nor
/// `claude-opus-5-1`.
fn names(model: &str, id: &str) -> bool {
    let Some(rest) = model.strip_prefix(id) else {
        return false;
    };
    if rest.is_empty() || rest.starts_with(['[', '@']) {
        return true;
    }
    rest.strip_prefix('-').is_some_and(|after| {
        let date = after.split(['-', '[', '@']).next().unwrap_or_default();
        date.len() == 8 && date.bytes().all(|byte| byte.is_ascii_digit())
    })
}

#[cfg(test)]
mod tests {
    use super::{Usage, context_percent, context_window, cost_usd};

    /// A million tokens of each kind, one kind at a time, so a cost reads as
    /// the row's price.
    fn million(field: &str) -> Usage {
        let mut usage = Usage::default();
        match field {
            "input" => usage.input = 1_000_000,
            "output" => usage.output = 1_000_000,
            _ => usage.cache_read = 1_000_000,
        }
        usage
    }

    #[test]
    fn a_known_model_is_priced_at_its_row_and_has_its_window() {
        assert_eq!(cost_usd("claude-opus-5-5", &million("input")), Some(4.0));
        assert_eq!(cost_usd("claude-opus-5-5", &million("output")), Some(20.0));
        assert_eq!(
            cost_usd("claude-opus-5-5-20261001", &million("input")),
            Some(4.0)
        );
        assert_eq!(
            cost_usd("claude-opus-5-5[1m]", &million("input")),
            Some(4.0)
        );
        assert_eq!(cost_usd("claude-opus-5", &million("input")), Some(5.0));
        assert_eq!(cost_usd("claude-haiku-4-5", &million("cache")), Some(0.10));

        assert_eq!(context_window("claude-opus-5-5"), Some(1_000_000));
        assert_eq!(context_percent(404_020, 1_000_000), 40);
        assert_eq!(context_percent(5_000, 1_000_000), 1);
        assert_eq!(context_percent(4_999, 1_000_000), 0);
        assert_eq!(context_percent(2_000_000, 1_000_000), 100);
        assert_eq!(context_percent(1, 0), 100);
    }

    #[test]
    fn cache_writes_cost_by_their_lifetime() {
        let unsplit = Usage {
            cache_creation: 1_000_000,
            ..Usage::default()
        };
        let split = Usage {
            cache_creation: 1_000_000,
            cache_split: Some((0, 1_000_000)),
            ..Usage::default()
        };

        assert_eq!(cost_usd("claude-opus-5-5", &unsplit), Some(5.0));
        assert_eq!(cost_usd("claude-opus-5-5", &split), Some(8.0));
    }

    #[test]
    fn an_unnamed_claude_model_falls_back_to_its_family_for_cost_and_window() {
        assert_eq!(cost_usd("claude-sonnet-9", &million("input")), Some(2.0));
        assert_eq!(cost_usd("claude-opus-9-9", &million("input")), Some(4.0));
        assert_eq!(context_window("claude-sonnet-9"), Some(1_000_000));
        assert_eq!(context_window("claude-sonnet-5-5"), Some(1_000_000));
    }

    #[test]
    fn a_context_window_follows_the_family_and_version() {
        const LARGE: Option<u64> = Some(1_000_000);
        const SMALL: Option<u64> = Some(200_000);
        for (model, window) in [
            ("claude-opus-4-6[1m]", LARGE),
            ("claude-sonnet-4-5-20250929[1m]", LARGE),
            ("claude-unknown-1[1m]", LARGE),
            ("claude-fable-5", LARGE),
            ("claude-fable-5-1", LARGE),
            ("claude-mythos-5-1-20261001", LARGE),
            ("claude-opus-4-7", LARGE),
            ("claude-opus-4-8", LARGE),
            ("claude-opus-5", LARGE),
            ("claude-opus-5-20260801", LARGE),
            ("claude-opus-5-5", LARGE),
            ("claude-opus-5-5-20261001", LARGE),
            ("claude-opus-5-5@20261001", LARGE),
            ("claude-opus-5-6", LARGE),
            ("claude-opus-9-9", LARGE),
            ("claude-sonnet-5", LARGE),
            ("claude-sonnet-5@20260801", LARGE),
            ("claude-sonnet-5-5", LARGE),
            ("claude-sonnet-5-6", LARGE),
            ("claude-sonnet-9", LARGE),
            ("claude-haiku-5-5", LARGE),
            ("claude-haiku-6", LARGE),
            ("claude-opus-4-5", SMALL),
            ("claude-opus-4-5-20251101", SMALL),
            ("claude-opus-4-5@20251101", SMALL),
            ("claude-opus-4-1", SMALL),
            ("claude-opus-4", SMALL),
            ("claude-opus-4-20250514", SMALL),
            ("claude-haiku-4-5", SMALL),
            ("claude-haiku-4-5-20251001", SMALL),
            ("deepseek-flash", LARGE),
            ("deepseek-pro", LARGE),
            ("deepseek-pro-2", None),
            ("claude-opus-4-6", None),
            ("claude-opus-4-6-20260205", None),
            ("claude-sonnet-4", None),
            ("claude-sonnet-4-5", None),
            ("claude-sonnet-4-6", None),
            ("claude-haiku-5", None),
            ("claude-haiku-5-20260801", None),
            ("claude-3-5-sonnet-20241022", None),
            ("claude-opus", None),
            ("claude-opus-20250514", None),
            ("claude-opus-5-5-latest", None),
            ("claude-unknown-1", None),
            ("deepseek-chat", None),
            ("<synthetic>", None),
            ("gpt-5", None),
            ("", None),
        ] {
            assert_eq!(context_window(model), window, "{model:?}");
        }
    }

    #[test]
    fn an_unknown_model_gets_no_cost_and_no_window() {
        for model in [
            "deepseek-chat",
            "<synthetic>",
            "gpt-5",
            "claude-unknown-1",
            "",
        ] {
            assert_eq!(cost_usd(model, &million("input")), None, "{model:?}");
            assert_eq!(context_window(model), None, "{model:?}");
        }
    }
}
