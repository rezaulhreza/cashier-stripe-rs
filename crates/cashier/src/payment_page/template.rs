//! The built-in HTML of the payment page.

use super::PaymentPage;

const PAGE: &str = include_str!("page.html");

/// Renders the payment page.
pub(super) fn render(page: &PaymentPage) -> String {
    let amount = escape_html(&page.amount);
    let redirect = escape_html(&page.redirect);
    let data = script_json(page);
    fill(PAGE, |name| match name {
        "amount" => Some(amount.as_str()),
        "redirect" => Some(redirect.as_str()),
        "data" => Some(data.as_str()),
        _ => None,
    })
}

/// Renders a page with one message, for the error statuses.
pub(super) fn message_page(message: &str) -> String {
    format!(
        "<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
         <meta name=\"robots\" content=\"noindex\">\n<title>Payment</title>\n</head>\n\
         <body>\n<p>{}</p>\n</body>\n</html>\n",
        escape_html(message)
    )
}

/// Replaces each `{{name}}` in `template` in one pass, so a value that
/// contains `{{name}}` is never replaced again. Unknown names stay as they
/// are.
fn fill<'a>(template: &str, value: impl Fn(&str) -> Option<&'a str>) -> String {
    let mut out = String::with_capacity(template.len() + 1024);
    let mut rest = template;
    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        if let Some((end, replacement)) = after
            .find("}}")
            .and_then(|end| Some((end, value(&after[..end])?)))
        {
            out.push_str(replacement);
            rest = &after[end + 2..];
        } else {
            out.push_str("{{");
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

/// Escapes text for an HTML text node or a quoted attribute value.
fn escape_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

/// Serializes the page data as JSON that is safe inside a `<script>`
/// element: `<`, `>` and `&` are written as Unicode escapes, so no value can
/// close the element.
fn script_json(page: &PaymentPage) -> String {
    // Serializing a struct of strings and vectors of strings cannot fail.
    let json = serde_json::to_string(page).unwrap_or_else(|_| "{}".to_owned());
    json.replace('<', "\\u003c")
        .replace('>', "\\u003e")
        .replace('&', "\\u0026")
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fill_replaces_each_placeholder_once() {
        let out = fill("<p>{{a}}</p><p>{{b}}</p>{{unknown}}", |name| match name {
            "a" => Some("{{b}}"),
            "b" => Some("two"),
            _ => None,
        });
        assert_eq!(out, "<p>{{b}}</p><p>two</p>{{unknown}}");
    }

    #[test]
    fn escape_html_escapes_markup_and_quotes() {
        assert_eq!(
            escape_html(r#"<a href="x">'&'</a>"#),
            "&lt;a href=&quot;x&quot;&gt;&#39;&amp;&#39;&lt;/a&gt;"
        );
    }
}
