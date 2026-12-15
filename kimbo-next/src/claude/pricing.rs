//! Claude model prices and the HUD's number formats (A10).
//!
//! Anthropic list prices, cached 2026-11-03; there is no API to fetch them,
//! so they are updated by hand. An unknown model has no cost: the HUD then
//! shows `cost unknown` instead of a guess.

/// Dollars per million tokens.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Price {
    pub input: f64,
    pub output: f64,
}

const fn price(input: f64, output: f64) -> Price {
    Price { input, output }
}

/// Every current model's list price, by base model id.
pub const PRICES: &[(&str, Price)] = &[
    ("claude-fable-5-2", price(8.0, 40.0)),
    ("claude-fable-5-1", price(10.0, 50.0)),
    ("claude-fable-5", price(10.0, 50.0)),
    ("claude-opus-5-5", price(4.0, 20.0)),
    ("claude-opus-5", price(5.0, 25.0)),
    ("claude-opus-4-8", price(5.0, 25.0)),
    ("claude-opus-4-7", price(5.0, 25.0)),
    ("claude-opus-4-6", price(5.0, 25.0)),
    ("claude-sonnet-5-5", price(2.0, 10.0)),
    ("claude-sonnet-5", price(2.0, 10.0)),
    ("claude-sonnet-4-6", price(3.0, 15.0)),
    ("claude-haiku-5-5", price(0.10, 0.50)),
    ("claude-haiku-4-5", price(1.0, 5.0)),
];

/// The price of `model`: its exact id, else its base id with a `[...]`
/// suffix (`[1m]`) and then a `-YYYYMMDD` date suffix taken off.
fn price_of(model: &str) -> Option<Price> {
    let find = |id: &str| PRICES.iter().find(|(m, _)| *m == id).map(|(_, p)| *p);
    if let Some(p) = find(model) {
        return Some(p);
    }
    let base = match model.find('[') {
        Some(at) if model.ends_with(']') => &model[..at],
        _ => model,
    };
    if let Some(p) = find(base) {
        return Some(p);
    }
    let (stem, date) = base.rsplit_once('-')?;
    (date.len() == 8 && date.bytes().all(|b| b.is_ascii_digit()))
        .then(|| find(stem))
        .flatten()
}

/// Estimated dollars for `input` and `output` tokens of `model`; `None`
/// for no model or one not in [`PRICES`].
pub fn estimate_cost(model: Option<&str>, input: u64, output: u64) -> Option<f64> {
    let p = price_of(model?)?;
    Some(input as f64 / 1_000_000.0 * p.input + output as f64 / 1_000_000.0 * p.output)
}

/// "0", "999", "1.5K", "45K", "1.2M", "2M": today's HUD rounding (one
/// decimal below 10K, whole K from there, one decimal in M, no ".0").
pub fn format_tokens(n: u64) -> String {
    if n < 1_000 {
        return n.to_string();
    }
    if n < 1_000_000 {
        let k = n as f64 / 1_000.0;
        return if k >= 10.0 {
            format!("{}K", k.round())
        } else {
            format!("{}K", trim_trailing_zero(format!("{k:.1}")))
        };
    }
    let m = n as f64 / 1_000_000.0;
    format!("{}M", trim_trailing_zero(format!("{m:.1}")))
}

fn trim_trailing_zero(s: String) -> String {
    match s.strip_suffix(".0") {
        Some(t) => t.to_string(),
        None => s,
    }
}

/// "0m", "12m", "1h 5m".
pub fn format_duration(ms: u64) -> String {
    let minutes = ms / 60_000;
    if minutes < 60 {
        return format!("{minutes}m");
    }
    format!("{}h {}m", minutes / 60, minutes % 60)
}

/// "~$2.30".
pub fn format_cost(dollars: f64) -> String {
    format!("~${dollars:.2}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_current_model_has_a_price() {
        assert_eq!(
            estimate_cost(Some("claude-sonnet-5-5"), 1_000_000, 1_000_000),
            Some(12.0)
        );
        assert_eq!(
            estimate_cost(Some("claude-opus-5-5[1m]"), 1_000_000, 1_000_000),
            estimate_cost(Some("claude-opus-5-5"), 1_000_000, 1_000_000)
        );
        assert_eq!(
            estimate_cost(Some("claude-opus-5-5"), 1_000_000, 0),
            Some(4.0)
        );
        assert_eq!(
            estimate_cost(Some("claude-haiku-5-5"), 1_000_000, 0),
            Some(0.10)
        );
        // A dated id is looked up by its base id.
        assert_eq!(
            estimate_cost(Some("claude-haiku-4-5-20251001"), 0, 1_000_000),
            Some(5.0)
        );
        // The table, exactly.
        let want: &[(&str, f64, f64)] = &[
            ("claude-fable-5-2", 8.0, 40.0),
            ("claude-fable-5-1", 10.0, 50.0),
            ("claude-fable-5", 10.0, 50.0),
            ("claude-opus-5-5", 4.0, 20.0),
            ("claude-opus-5", 5.0, 25.0),
            ("claude-opus-4-8", 5.0, 25.0),
            ("claude-opus-4-7", 5.0, 25.0),
            ("claude-opus-4-6", 5.0, 25.0),
            ("claude-sonnet-5-5", 2.0, 10.0),
            ("claude-sonnet-5", 2.0, 10.0),
            ("claude-sonnet-4-6", 3.0, 15.0),
            ("claude-haiku-5-5", 0.10, 0.50),
            ("claude-haiku-4-5", 1.0, 5.0),
        ];
        assert_eq!(PRICES.len(), want.len());
        for ((id, price), (want_id, input, output)) in PRICES.iter().zip(want) {
            assert_eq!(id, want_id);
            assert_eq!(price.input, *input, "{id}");
            assert_eq!(price.output, *output, "{id}");
            // Each id is found by itself, not by a longer or shorter one.
            assert_eq!(
                estimate_cost(Some(id), 1_000_000, 1_000_000),
                Some(input + output),
                "{id}"
            );
        }
    }

    #[test]
    fn unknown_model_has_no_cost() {
        assert_eq!(estimate_cost(Some("claude-future-9"), 1, 1), None);
        assert_eq!(estimate_cost(Some(""), 1, 1), None);
        assert_eq!(estimate_cost(Some("claude-opus"), 1, 1), None);
        assert_eq!(estimate_cost(None, 1, 1), None);
    }

    #[test]
    fn formats_match_today() {
        // src-ui/claude-hud.test.ts, verbatim.
        assert_eq!(format_tokens(0), "0");
        assert_eq!(format_tokens(999), "999");
        assert_eq!(format_tokens(1_500), "1.5K");
        assert_eq!(format_tokens(45_000), "45K");
        assert_eq!(format_tokens(1_200_000), "1.2M");
        assert_eq!(format_tokens(2_000_000), "2M");
        assert_eq!(format_duration(0), "0m");
        assert_eq!(format_duration(59_000), "0m");
        assert_eq!(format_duration(60_000), "1m");
        assert_eq!(format_duration(12 * 60_000), "12m");
        assert_eq!(format_duration(3_600_000), "1h 0m");
        assert_eq!(format_duration(3_600_000 + 5 * 60_000), "1h 5m");
        assert_eq!(format_cost(2.3), "~$2.30");
        assert_eq!(format_cost(0.0), "~$0.00");
        assert_eq!(format_cost(123.456), "~$123.46");
        // The brief's extra cases.
        assert_eq!(format_duration(65 * 60_000), "1h 5m");
        // Today's rounding: whole K from 10K, one decimal below.
        assert_eq!(format_tokens(1_000), "1K");
        assert_eq!(format_tokens(9_940), "9.9K");
        assert_eq!(format_tokens(12_500), "13K");
    }
}
