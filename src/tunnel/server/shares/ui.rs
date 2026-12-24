//! HTML rendering helpers for public SSMCP share listings.
use axum::{
    http::header,
    response::{IntoResponse, Response},
};
use std::fmt::Write as _;

fn write_escaped(out: &mut String, s: &str) {
    out.reserve(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
}

#[cfg(test)]
fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    write_escaped(&mut out, s);
    out
}

pub(super) fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64;
    let mut unit = 0usize;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    if value >= 100.0 {
        format!("{value:.0} {}", UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

pub(super) fn page(title: &str, links: Vec<(String, String, bool, Option<u64>)>) -> Response {
    let dir_count = links.iter().filter(|(_, _, dir, _)| *dir).count();
    let file_count = links.len().saturating_sub(dir_count);
    let show_filter = links.len() > 5;
    let mut body = String::with_capacity(4096 + links.len().saturating_mul(160));
    body.push_str(
        r#"<!doctype html><html lang="zh-CN"><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>"#,
    );
    write_escaped(&mut body, title);
    body.push_str(
        r#" · SSMCP</title>
<style>
:root{color-scheme:light dark;font:15px/1.6 system-ui,-apple-system,"Segoe UI",sans-serif;--bg:#faf8f4;--ink:#28231d;--body:#4c443a;--muted:#74685a;--soft:#f2eee7;--hover:#eae4da;--line:#ded6ca;--accent:#91431f;--accent-hover:#6e2d12;--accent-soft:#f1e2d3;--mono:ui-monospace,"Roboto Mono","Cascadia Mono",monospace;--serif:Georgia,"Songti SC","Noto Serif CJK SC",serif}
@media (prefers-color-scheme:dark){:root{--bg:#141210;--ink:#e8e1d8;--body:#c8c0b5;--muted:#9a9083;--soft:#1b1815;--hover:#24201b;--line:#302a23;--accent:#dba779;--accent-hover:#f1c49c;--accent-soft:#2b2119}}
*{box-sizing:border-box}
body{max-width:46rem;margin:0 auto;padding:clamp(1.6rem,6vh,4rem) clamp(1.1rem,4vw,2rem) 3.5rem;background:var(--bg);color:var(--ink)}
header{border-bottom:1px solid var(--line);padding-bottom:1rem;margin-bottom:1.25rem}
.brand{display:inline-flex;align-items:center;gap:.45rem;font:600 .78rem/1 var(--mono);letter-spacing:.06em;color:var(--accent);text-transform:uppercase}
h1{font:600 clamp(1.5rem,4.5vw,2.1rem)/1.22 var(--serif);letter-spacing:-.025em;margin:.45rem 0 .65rem;overflow-wrap:anywhere}
.meta{display:flex;flex-wrap:wrap;gap:.5rem;align-items:center;color:var(--muted);font-size:.82rem}
.badge{display:inline-flex;align-items:center;padding:.18rem .55rem;border-radius:999px;background:var(--soft);border:1px solid var(--line);font:500 .78rem/1.3 var(--mono);color:var(--body)}
.search-wrap{margin:0 0 1rem}
.search{width:100%;padding:.65rem .85rem;border:1px solid var(--line);border-radius:10px;background:var(--soft);color:var(--ink);font:inherit;outline:none;transition:border-color .15s,background .15s}
.search:focus{border-color:var(--accent);background:var(--bg)}
.list{border:1px solid var(--line);border-radius:12px;overflow:hidden;background:var(--soft)}
.item{display:flex;align-items:center;justify-content:space-between;gap:1rem;text-decoration:none;color:inherit;padding:.85rem 1rem;border-bottom:1px solid var(--line);transition:background .15s,color .15s}
.item:last-child{border-bottom:0}
.item:hover,.item:focus-visible{background:var(--hover);color:var(--accent-hover);outline:none}
.name{display:flex;align-items:center;gap:.65rem;min-width:0}
.icon{flex-shrink:0;width:1.35rem;text-align:center;font:600 .88rem/1 var(--mono);color:var(--accent)}
b{font-weight:520;overflow-wrap:anywhere}
.tag{flex-shrink:0;color:var(--muted);font:.82rem/1.2 var(--mono);white-space:nowrap}
.item:hover .tag{color:var(--accent)}
.empty{padding:2.2rem 1.2rem;text-align:center;color:var(--muted);border:1px dashed var(--line);border-radius:12px;background:var(--soft)}
.hidden{display:none!important}
footer{margin-top:1.5rem;color:var(--muted);font-size:.78rem;text-align:center}
@media (max-width:30rem){.item{padding:.8rem .85rem}.tag{font-size:.76rem}}
</style><main><header><div class="brand">&gt;_ SSMCP · 文件分享</div>"#,
    );
    body.push_str("<h1>");
    write_escaped(&mut body, title);
    body.push_str("</h1>");
    let _ = write!(
        body,
        r#"<div class="meta"><span class="badge">目录 {dir_count}</span><span class="badge">文件 {file_count}</span></div></header>"#
    );
    if links.is_empty() {
        body.push_str(r#"<div class="empty">暂无可访问的文件</div>"#);
    } else {
        if show_filter {
            body.push_str(
                r#"<div class="search-wrap"><input id="q" class="search" type="search" placeholder="筛选文件名或目录… (按 / 聚焦)" aria-label="筛选文件"></div>"#,
            );
        }
        body.push_str(r#"<div class="list" id="share-list">"#);
        for (href, name, directory, size) in links {
            let icon = if directory { "▸" } else { "·" };
            let (tag, title_attr) = if directory {
                ("目录 →".to_owned(), String::new())
            } else {
                match size {
                    Some(n) => (format!("{} ↓", human_size(n)), format!(r#" title="{n} B""#)),
                    None => ("下载 ↓".to_owned(), String::new()),
                }
            };
            body.push_str(r#"<a class="item" href=""#);
            write_escaped(&mut body, &href);
            body.push_str(r#"" data-name=""#);
            let lower = name.to_lowercase();
            write_escaped(&mut body, &lower);
            let _ = write!(
                body,
                r#""><span class="name"><span class="icon" aria-hidden="true">{icon}</span><b>"#
            );
            write_escaped(&mut body, &name);
            let _ = write!(
                body,
                r#"</b></span><span class="tag"{title_attr}>{tag}</span></a>"#
            );
        }
        body.push_str("</div>");
        if show_filter {
            body.push_str(
                r##"<div id="empty-filter" class="empty hidden">没有匹配的文件或目录</div>
<script>(function(){var q=document.getElementById("q"),items=[].slice.call(document.querySelectorAll("#share-list .item")),empty=document.getElementById("empty-filter");if(!q)return;function run(){var v=q.value.trim().toLowerCase(),shown=0;items.forEach(function(el){var ok=!v||el.dataset.name.indexOf(v)!==-1;el.classList.toggle("hidden",!ok);if(ok)shown++;});empty.classList.toggle("hidden",shown>0);}q.addEventListener("input",run);document.addEventListener("keydown",function(e){if(e.key==="/"&&document.activeElement!==q){e.preventDefault();q.focus();}else if(e.key==="Escape"&&document.activeElement===q){q.value="";run();q.blur();}});})();</script>"##,
            );
        }
    }
    body.push_str("<footer>Powered by SSMCP</footer></main></html>");
    ([(header::CONTENT_TYPE, "text/html; charset=utf-8")], body).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::to_bytes;

    #[test]
    fn human_size_formats_binary_units() {
        assert_eq!(human_size(0), "0 B");
        assert_eq!(human_size(512), "512 B");
        assert_eq!(human_size(1024), "1.0 KiB");
        assert_eq!(human_size(1536), "1.5 KiB");
        assert_eq!(human_size(1024 * 1024 * 12), "12.0 MiB");
        assert_eq!(human_size(1024 * 1024 * 250), "250 MiB");
        assert_eq!(human_size(1024_u64.pow(3) * 3), "3.0 GiB");
    }

    #[test]
    fn escape_protects_html_entities() {
        assert_eq!(
            escape(r#"<script>"a&b"</script>'x'"#),
            "&lt;script&gt;&quot;a&amp;b&quot;&lt;/script&gt;&#39;x&#39;"
        );
    }

    #[tokio::test]
    async fn page_renders_empty_and_filterable_listings() {
        let empty = page("Empty <Root>", Vec::new());
        let html = String::from_utf8(
            to_bytes(empty.into_body(), 1024 * 64)
                .await
                .unwrap()
                .to_vec(),
        )
        .unwrap();
        assert!(html.contains("Empty &lt;Root&gt;"));
        assert!(html.contains("暂无可访问的文件"));
        assert!(!html.contains(r#"id="q""#));

        let links: Vec<_> = (0..6)
            .map(|i| {
                (
                    format!("/mcp/_shares/f{i}"),
                    format!("file-{i}.txt"),
                    i == 0,
                    if i == 0 {
                        None
                    } else {
                        Some(2048 * (i as u64))
                    },
                )
            })
            .collect();
        let populated = page("Shared", links);
        let html = String::from_utf8(
            to_bytes(populated.into_body(), 1024 * 64)
                .await
                .unwrap()
                .to_vec(),
        )
        .unwrap();
        assert!(html.contains(r#"id="q""#));
        assert!(html.contains("目录 1"));
        assert!(html.contains("文件 5"));
        assert!(html.contains("2.0 KiB ↓"));
        assert!(html.contains("目录 →"));
    }
}
