//! Amount formatting for display.

/// Options for [`format_amount`].
#[non_exhaustive]
#[derive(Debug, Clone, Default)]
pub struct FormatOptions {
    /// The least number of fraction digits to show.
    ///
    /// `Some(0)` drops trailing zeros, as ICU does: `$10.00` becomes `$10` and
    /// `$10.50` becomes `$10.5`.
    pub min_fraction_digits: Option<u8>,
}

/// Currency data: ISO code, display symbol (English locale) and the exponent of
/// the amounts that Stripe sends. An empty symbol means the currency prints as
/// its ISO code.
const CURRENCIES: &[(&str, &str, u8)] = &[
    ("USD", "$", 2),
    ("EUR", "€", 2),
    ("GBP", "£", 2),
    ("JPY", "¥", 0),
    ("CAD", "CA$", 2),
    ("AUD", "A$", 2),
    ("NZD", "NZ$", 2),
    ("HKD", "HK$", 2),
    ("MXN", "MX$", 2),
    ("TWD", "NT$", 2),
    ("BRL", "R$", 2),
    ("CNY", "CN¥", 2),
    ("INR", "₹", 2),
    ("ILS", "₪", 2),
    ("KRW", "₩", 0),
    ("PHP", "₱", 2),
    ("VND", "₫", 0),
    ("XAF", "FCFA", 0),
    ("XOF", "F\u{202f}CFA", 0),
    ("XPF", "CFPF", 0),
    // Zero-decimal currencies without a short symbol.
    ("BIF", "", 0),
    ("CLP", "", 0),
    ("DJF", "", 0),
    ("GNF", "", 0),
    ("KMF", "", 0),
    ("MGA", "", 0),
    ("PYG", "", 0),
    ("RWF", "", 0),
    ("VUV", "", 0),
    // Stripe sends these as two-decimal amounts whose decimals are always 00,
    // so 500 is 5 ISK. `WHOLE_UNIT_CURRENCIES` hides the empty fraction.
    ("ISK", "", 2),
    ("UGX", "", 2),
    // Three-decimal currencies.
    ("BHD", "", 3),
    ("IQD", "", 3),
    ("JOD", "", 3),
    ("KWD", "", 3),
    ("LYD", "", 3),
    ("OMR", "", 3),
    ("TND", "", 3),
];

/// Currencies that show no fraction digits by default, although their Stripe
/// amounts have an exponent of 2.
const WHOLE_UNIT_CURRENCIES: &[&str] = &["ISK", "UGX"];

/// Formats `amount` (in the currency's minor unit) as a display string.
///
/// The output puts the symbol first, uses `,` as the thousands separator
/// and puts a minus sign before the symbol. Every locale uses these rules.
/// Apps that need more can apply their own formatter. Currency codes are
/// case-insensitive. An unknown code prints as the upper-case code
/// and a space, with two fraction digits. ISK and UGX amounts are in
/// hundredths, as Stripe sends them, and print with no fraction digits:
/// `500` in ISK prints as `ISK 5`.
///
/// ```
/// use cashier::money::{format_amount, FormatOptions};
///
/// assert_eq!(format_amount(123_456, "usd", "en", &FormatOptions::default()), "$1,234.56");
/// ```
#[must_use]
pub fn format_amount(
    amount: i64,
    currency: &str,
    _locale: &str,
    options: &FormatOptions,
) -> String {
    let code = currency.to_ascii_uppercase();
    let (symbol, exponent) = CURRENCIES
        .iter()
        .find(|(c, _, _)| *c == code)
        .map_or(("", 2), |(_, symbol, exponent)| (*symbol, *exponent));
    let prefix = if symbol.is_empty() {
        format!("{code} ")
    } else {
        symbol.to_owned()
    };

    let magnitude = amount.unsigned_abs();
    let divisor = 10u64.pow(u32::from(exponent));
    let whole = group_thousands(magnitude / divisor);
    let fraction = magnitude % divisor;

    let mut digits = if exponent == 0 {
        String::new()
    } else {
        format!("{fraction:0width$}", width = usize::from(exponent))
    };
    let default_min = if WHOLE_UNIT_CURRENCIES.contains(&code.as_str()) {
        0
    } else {
        usize::from(exponent)
    };
    let min = options.min_fraction_digits.map_or(default_min, usize::from);
    while digits.len() > min && digits.ends_with('0') {
        digits.pop();
    }
    while digits.len() < min {
        digits.push('0');
    }

    let sign = if amount < 0 { "-" } else { "" };
    let separator = if digits.is_empty() { "" } else { "." };
    format!("{sign}{prefix}{whole}{separator}{digits}")
}

/// Formats `amount` with the formatter of the current
/// [`Cashier`](crate::Cashier), or with [`format_amount`] and the `en` locale
/// when there is none. `None` means the currency from the configuration, or
/// `usd` without a `Cashier`.
pub(crate) fn display(amount: i64, currency: Option<&str>) -> String {
    match crate::Cashier::current() {
        Ok(cashier) => cashier.format_amount(amount, currency, None, &FormatOptions::default()),
        Err(_) => format_amount(
            amount,
            currency.unwrap_or("usd"),
            "en",
            &FormatOptions::default(),
        ),
    }
}

fn group_thousands(value: u64) -> String {
    let raw = value.to_string();
    let mut reversed = String::with_capacity(raw.len() + raw.len() / 3);
    for (count, digit) in raw.chars().rev().enumerate() {
        if count > 0 && count.rem_euclid(3) == 0 {
            reversed.push(',');
        }
        reversed.push(digit);
    }
    reversed.chars().rev().collect()
}
