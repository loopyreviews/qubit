//! HTML email bodies in the website's style: an aurora-sky header with the lockup, a grey pane,
//! black pill buttons and the navy grid footer. Tables and inline styles only, so Gmail, Outlook
//! and Apple Mail agree; a `<style>` block adds dark mode where the client supports it.
//!
//! The header is an inline (CID) image, a polar twilight in light mode and an aurora at night in
//! dark mode, so it shows without loading anything from the web.

/// The header image in light and dark, attached inline as `cid:header-light` / `cid:header-dark`.
pub const HEADER_LIGHT: &[u8] = include_bytes!("../../assets/email/header-light.jpg");
pub const HEADER_DARK: &[u8] = include_bytes!("../../assets/email/header-dark.jpg");
/// The footer's grid (`cid:footer-grid`, a background) and its lockup (`cid:footer-lockup`).
pub const FOOTER_GRID: &[u8] = include_bytes!("../../assets/email/footer-grid.jpg");
pub const FOOTER_LOCKUP: &[u8] = include_bytes!("../../assets/email/footer-lockup.png");

const FONT: &str = "-apple-system,BlinkMacSystemFont,'Inter','Segoe UI','Helvetica Neue',Arial,sans-serif";
const MONO: &str = "ui-monospace,'SF Mono',SFMono-Regular,Menlo,Consolas,monospace";

/// One piece of an email body, in order.
pub enum Block<'a> {
    /// The lede: a lead sentence in the ink, then the rest muted, as one paragraph. With
    /// `avatar`, that name's initials avatar comes first.
    Lede { avatar: Option<&'a str>, lead: &'a str, rest: &'a str },
    /// A black pill button, followed by the link written out for clients that drop buttons.
    Button { label: &'a str, url: &'a str },
    /// A caption, then one value to copy in monospace on a white card.
    Code { caption: &'a str, value: &'a str },
    /// Label/value rows on a white card, with a green status line on top.
    Status { ok: &'a str, rows: &'a [(&'a str, &'a str)] },
    /// Small faint print.
    Note(&'a str),
}

pub struct Email<'a> {
    /// Shown by inboxes after the subject; hidden in the message.
    pub preheader: &'a str,
    /// The heading, and the document's `<title>`.
    pub title: &'a str,
    /// A heading in place of `title` with an organization's avatar in it: `(before, name)` reads
    /// "before [avatar] name".
    pub heading: Option<(&'a str, &'a str)>,
    pub blocks: &'a [Block<'a>],
}

/// The dashboard's avatar palette and pick (website/src/dashboard controls.tsx `avatarColor`, the same as
/// the app's ssh/widgets.rs): a wrapping 31x hash of the name's bytes.
const AVATAR_COLORS: [&str; 7] = ["#3b6ff5", "#16a34a", "#1593c9", "#e06832", "#1d4f8f", "#0e9aa7", "#c78816"];

fn avatar_color(name: &str) -> &'static str {
    let h = name.bytes().fold(7u32, |h, b| h.wrapping_mul(31).wrapping_add(u32::from(b)));
    AVATAR_COLORS[h as usize % AVATAR_COLORS.len()]
}

/// Up to two initials, as the dashboard draws them: the first letter of each word, splitting on
/// spaces, `@` and dots.
fn initials(name: &str) -> String {
    name.split(|c: char| c.is_whitespace() || c == '@' || c == '.')
        .filter(|w| !w.is_empty())
        .take(2)
        .filter_map(|w| w.chars().next())
        .flat_map(char::to_uppercase)
        .collect()
}

/// An initials avatar, sized to sit in its own table cell: a circle for a person, a rounded
/// square for an organization.
fn avatar(name: &str, size: u32, square: bool) -> String {
    let radius = if square { format!("{}px", size * 2 / 7) } else { "999px".into() };
    format!(
        r##"<div style="width:{size}px;height:{size}px;line-height:{size}px;border-radius:{radius};background:{bg};color:#ffffff;font-size:{fs}px;font-weight:600;letter-spacing:0.02em;text-align:center;font-family:{FONT};mso-line-height-rule:exactly">{ini}</div>"##,
        bg = avatar_color(name),
        fs = size * 2 / 5,
        ini = esc(&initials(name)),
    )
}

fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\'' => o.push_str("&#39;"),
            _ => o.push(c),
        }
    }
    o
}

/// A tile: one full-width cell with the site's 18px corners, and the
/// site's 6px gap above it.
fn tile(class: &str, bg: &str, pad: &str, inner: &str) -> String {
    format!(
        r##"<tr><td style="padding-top:6px"><table role="presentation" width="100%" cellpadding="0" cellspacing="0" border="0"><tr><td class="{class}" bgcolor="{bg}" style="background:{bg};border-radius:18px;padding:{pad}">{inner}</td></tr></table></td></tr>"##
    )
}

fn block(b: &Block) -> String {
    match b {
        Block::Lede { avatar: who, lead, rest } => {
            // 17px text on a 25px line; with an avatar, it's a 25px cell beside the text, so the
            // avatar centres on the first line and wrapped lines hang under the text.
            let text = format!(
                r##"<p class="muted" style="margin:0;font-size:17px;line-height:25px;color:#646c60;mso-line-height-rule:exactly"><b class="ink" style="font-weight:500;color:#181d16">{}</b> {}</p>"##,
                esc(lead),
                esc(rest)
            );
            match who {
                None => format!(r##"<div style="margin-top:14px">{text}</div>"##),
                Some(n) => format!(
                    r##"<table role="presentation" cellpadding="0" cellspacing="0" border="0" style="margin-top:14px"><tr><td valign="top" width="25" style="width:25px;padding:0 10px 0 0">{}</td><td valign="top">{text}</td></tr></table>"##,
                    avatar(n, 25, false)
                ),
            }
        }
        Block::Button { label, url } => {
            let (label, url) = (esc(label), esc(url));
            format!(
                r##"<table role="presentation" cellpadding="0" cellspacing="0" border="0" style="margin-top:28px"><tr><td class="btn" bgcolor="#141513" style="background:#141513;border-radius:999px"><a class="btn-ink" href="{url}" target="_blank" style="display:inline-block;padding:12px 24px;font-family:{FONT};font-size:16px;line-height:20px;font-weight:600;letter-spacing:-0.012em;color:#ffffff;text-decoration:none;border-radius:999px">{label}</a></td></tr></table><p class="faint" style="margin:18px 0 0;font-size:12.5px;line-height:1.5;color:#8c9389">Button not working? Paste this link into your browser:<br><a class="muted" href="{url}" target="_blank" style="color:#646c60;text-decoration:underline;word-break:break-all;font-family:{MONO};font-size:12px">{url}</a></p>"##
            )
        }
        Block::Status { ok, rows } => {
            let mut trs = String::new();
            for (k, v) in rows.iter() {
                trs.push_str(&format!(
                    r##"<tr><td class="faint rule" style="padding:11px 0;border-top:1px solid rgba(24,29,22,0.08);font-size:13px;color:#8c9389;white-space:nowrap" width="110">{}</td><td class="ink rule" style="padding:11px 0;border-top:1px solid rgba(24,29,22,0.08);font-family:{MONO};font-size:13px;color:#181d16;word-break:break-all">{}</td></tr>"##,
                    esc(k),
                    esc(v)
                ));
            }
            format!(
                r##"<table role="presentation" width="100%" cellpadding="0" cellspacing="0" border="0" style="margin-top:28px"><tr><td class="card" bgcolor="#ffffff" style="background:#ffffff;border-radius:14px;padding:16px 20px 6px"><p style="margin:0 0 12px;font-size:13px;font-weight:600;color:#1f8a57"><span style="display:inline-block;width:8px;height:8px;border-radius:999px;background:#2fbf71;margin-right:8px;vertical-align:1px"></span>{}</p><table role="presentation" width="100%" cellpadding="0" cellspacing="0" border="0">{trs}</table></td></tr></table>"##,
                esc(ok)
            )
        }
        Block::Note(t) => format!(
            r##"<p class="faint" style="margin:28px 0 0;font-size:12.5px;line-height:1.5;color:#8c9389">{}</p>"##,
            esc(t)
        ),
        Block::Code { caption, value } => format!(
            r##"<p class="muted" style="margin:28px 0 0;font-size:13px;line-height:1.5;color:#646c60">{}</p><table role="presentation" width="100%" cellpadding="0" cellspacing="0" border="0" style="margin-top:10px"><tr><td class="card ink" bgcolor="#ffffff" style="background:#ffffff;border-radius:14px;padding:16px 20px;font-family:{MONO};font-size:15px;line-height:1.5;letter-spacing:0.02em;color:#181d16;word-break:break-all">{}</td></tr></table>"##,
            esc(caption),
            esc(value)
        ),
    }
}

const STYLE: &str = r##"
:root { color-scheme: light dark; supported-color-schemes: light dark; }
body { margin: 0; padding: 0; -webkit-text-size-adjust: 100%; }
a { color: inherit; }
@media (max-width: 600px) {
  .pad { padding-left: 8px !important; padding-right: 8px !important; }
  .pane { padding: 28px 22px 30px !important; }
  .h1 { font-size: 24px !important; }
}
@media (prefers-color-scheme: dark) {
  .page { background: #000000 !important; }
  .pane { background: #141415 !important; }
  .card { background: #1e1e20 !important; }
  .chip { background: #2a2a2d !important; }
  .rule { border-color: rgba(240,240,242,0.1) !important; }
  .ink { color: #f0f0f2 !important; }
  .muted { color: #8e8e94 !important; }
  .faint { color: #6b6b71 !important; }
  .btn { background: #ececea !important; }
  .btn-ink { color: #111211 !important; }
  .hdr-light { display: none !important; }
  .hdr-dark { display: block !important; max-height: none !important; overflow: visible !important; }
}
"##;

/// The full HTML document.
pub fn render(e: &Email) -> String {
    const H1: &str = "margin:0;font-size:28px;line-height:34px;font-weight:600;letter-spacing:-0.022em;color:#181d16;mso-line-height-rule:exactly";
    let mut pane = match e.heading {
        None => format!(r##"<h1 class="ink h1" style="{H1}">{}</h1>"##, esc(e.title)),
        // Three cells on one 34px line: the words either side and a 32px avatar centred between.
        Some((before, name)) => format!(
            r##"<table role="presentation" cellpadding="0" cellspacing="0" border="0" aria-label="{label}"><tr><td valign="middle" style="padding:0 10px 0 0;white-space:nowrap"><h1 class="ink h1" style="{H1}">{before}</h1></td><td valign="middle" width="32" style="width:32px;padding:0 10px 0 0">{av}</td><td valign="middle"><h1 class="ink h1" style="{H1}">{name}</h1></td></tr></table>"##,
            label = esc(e.title),
            before = esc(before),
            av = avatar(name, 32, true),
            name = esc(name),
        ),
    };
    for b in e.blocks {
        pane.push_str(&block(b));
    }

    let header = r##"<tr><td><img class="hdr-light" src="cid:header-light" width="560" alt="Qubit" style="display:block;width:100%;max-width:560px;height:auto;border:0;border-radius:18px;background:#dbe3fb"><div class="hdr-dark" style="display:none;max-height:0;overflow:hidden;mso-hide:all"><img src="cid:header-dark" width="560" alt="Qubit" style="display:block;width:100%;max-width:560px;height:auto;border:0;border-radius:18px;background:#0a1638"></div></td></tr>"##;

    // The site's footer: navy, with a grid fading in towards the bottom. Clients without
    // background images get the plain navy.
    let footer = r##"<tr><td style="padding-top:6px"><table role="presentation" width="100%" cellpadding="0" cellspacing="0" border="0"><tr><td bgcolor="#08162a" background="cid:footer-grid" style="background-color:#08162a;background-image:url('cid:footer-grid');background-size:100% auto;background-position:center bottom;background-repeat:no-repeat;border-radius:18px;padding:34px 32px 30px"><img src="cid:footer-lockup" width="113" height="35" alt="Qubit" style="display:block;width:113px;height:35px;border:0"><p style="margin:14px 0 0;font-size:13.5px;line-height:1.5;color:#cfe3f8">Kubernetes and SSH, in one native app.</p><p style="margin:44px 0 0;font-size:13px;line-height:1.5;color:#cfe3f8"><a href="https://usequbit.app/docs" style="color:#cfe3f8;text-decoration:none">Docs</a><span style="color:#5d7493">&nbsp;&nbsp;&middot;&nbsp;&nbsp;</span><a href="https://usequbit.app/docs/security/zero-knowledge" style="color:#cfe3f8;text-decoration:none">Security</a><span style="color:#5d7493">&nbsp;&nbsp;&middot;&nbsp;&nbsp;</span><a href="https://usequbit.app/blog" style="color:#cfe3f8;text-decoration:none">Blog</a><span style="color:#5d7493">&nbsp;&nbsp;&middot;&nbsp;&nbsp;</span><a href="https://usequbit.app" style="color:#cfe3f8;text-decoration:none">usequbit.app</a></p></td></tr></table></td></tr>"##;

    format!(
        r##"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta name="color-scheme" content="light dark">
<meta name="supported-color-schemes" content="light dark">
<title>{title}</title>
<style>{STYLE}</style>
</head>
<body class="page" style="margin:0;padding:0;background:#ffffff">
<div style="display:none;max-height:0;overflow:hidden;mso-hide:all;font-size:1px;line-height:1px;color:transparent">{preheader}&#8203;&nbsp;&#8203;&nbsp;&#8203;&nbsp;&#8203;&nbsp;&#8203;&nbsp;&#8203;&nbsp;&#8203;&nbsp;&#8203;&nbsp;</div>
<table role="presentation" class="page" width="100%" cellpadding="0" cellspacing="0" border="0" bgcolor="#ffffff" style="background:#ffffff">
<tr><td align="center" class="pad" style="padding:24px 12px 32px">
<table role="presentation" width="100%" cellpadding="0" cellspacing="0" border="0" style="max-width:560px;font-family:{FONT};-webkit-font-smoothing:antialiased">
{header}
{pane_tile}
{footer}
</table>
</td></tr>
</table>
</body>
</html>
"##,
        title = esc(e.title),
        preheader = esc(e.preheader),
        pane_tile = tile("pane", "#f2f2f0", "40px 36px 36px", &pane),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_and_renders_every_block() {
        let html = render(&Email {
            preheader: "pre <x>",
            title: "Join \"A&B\"",
            heading: Some(("Join", "A&B")),
            blocks: &[
                Block::Lede { avatar: Some("Grace <Hopper>"), lead: "Lead.", rest: "Rest <b>." },
                Block::Button { label: "Go", url: "https://q.example.com/?a=1&b=2" },
                Block::Status { ok: "Works", rows: &[("Server", "https://q.example.com")] },
                Block::Note("note"),
                Block::Code { caption: "c", value: "tok<en>" },
            ],
        });
        assert!(html.contains("Join &quot;A&amp;B&quot;"));
        assert!(html.contains("Rest &lt;b&gt;."));
        assert!(html.contains("https://q.example.com/?a=1&amp;b=2"));
        assert!(html.contains("tok&lt;en&gt;"));
        assert!(html.contains("cid:header-light") && html.contains("cid:header-dark"));
        assert!(html.contains("cid:footer-grid") && html.contains("cid:footer-lockup"));
        assert!(!html.contains("<x>"));
    }

    #[test]
    fn avatars_match_the_dashboard() {
        assert_eq!(initials("grace@example.com"), "GE");
        assert_eq!(initials("Platform Team"), "PT");
        assert_eq!(initials("  ada  "), "A");
        assert_eq!(initials(""), "");
        // The colours controls.tsx avatarColor picks for these names.
        assert_eq!(avatar_color("grace@example.com"), "#c78816");
        assert_eq!(avatar_color("Platform Team"), "#c78816");
        let a = avatar("<b>", 24, true);
        assert!(a.contains(">&lt;</div>"));
    }
}
