//! HTML rendering helpers for public SSMCP share listings (Google Drive-aligned layout).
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
    let mut body = String::with_capacity(8192 + links.len().saturating_mul(240));
    body.push_str(
        r#"<!doctype html><html lang="zh-CN"><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>"#,
    );
    write_escaped(&mut body, title);
    body.push_str(
        r#" · SSMCP</title>
<style>
:root{color-scheme:light dark;font:14px/1.5 system-ui,-apple-system,"Segoe UI",Roboto,sans-serif;--bg:#f8fafd;--surface:#fff;--pill:#e9eef6;--ink:#1f1f1f;--muted:#5f6368;--line:#e0e3e7;--hover:#edf2fc;--accent:#0b57d0;--accent-bg:#c2e7ff;--accent-ink:#001d35;--star:#f9ab00}
@media (prefers-color-scheme:dark){:root{--bg:#131314;--surface:#1e1f20;--pill:#282a2c;--ink:#e3e3e3;--muted:#9aa0a6;--line:#333537;--hover:#2d2f31;--accent:#a8c7fa;--accent-bg:#004a77;--accent-ink:#c2e7ff;--star:#fdd663}}
*{box-sizing:border-box}
body{margin:0;background:var(--bg);color:var(--ink);min-height:100vh;display:flex;flex-direction:column}
.topbar{display:flex;align-items:center;gap:12px;padding:10px 16px;position:sticky;top:0;background:var(--bg);z-index:10;border-bottom:1px solid var(--line)}
.brand{display:flex;align-items:center;gap:8px;font-weight:600;font-size:15px;white-space:nowrap;color:var(--ink)}
.brand-dot{width:10px;height:10px;border-radius:3px;background:var(--accent)}
.search-pill{flex:1;max-width:680px;display:flex;align-items:center;background:var(--pill);border-radius:999px;padding:0 16px;height:42px;gap:8px}
.search-pill input{flex:1;border:0;background:transparent;color:var(--ink);font:inherit;outline:none;min-width:0}
.shell{flex:1;display:flex;max-width:1200px;width:100%;margin:0 auto;padding:16px;gap:16px}
.sidebar{width:200px;flex-shrink:0;display:flex;flex-direction:column;gap:4px}
.nav-btn{display:flex;align-items:center;gap:12px;border:0;background:transparent;color:var(--ink);padding:10px 16px;border-radius:999px;font:500 14px/1.2 inherit;cursor:pointer;text-align:left;transition:background .15s}
.nav-btn:hover{background:var(--hover)}
.nav-btn.active{background:var(--accent-bg);color:var(--accent-ink);font-weight:600}
main{flex:1;min-width:0;background:var(--surface);border-radius:16px;padding:20px;border:1px solid var(--line)}
.header{display:flex;flex-wrap:wrap;align-items:center;justify-content:space-between;gap:12px;margin-bottom:16px}
h1{font-size:20px;font-weight:600;margin:0;overflow-wrap:anywhere}
.meta{display:flex;gap:8px;align-items:center;color:var(--muted);font-size:12px}
.badge{padding:3px 10px;border-radius:999px;background:var(--pill);color:var(--muted)}
.view-toggle{display:flex;border:1px solid var(--line);border-radius:999px;overflow:hidden}
.view-toggle button{border:0;background:transparent;color:var(--muted);padding:6px 12px;font-size:12px;cursor:pointer}
.view-toggle button.active{background:var(--accent-bg);color:var(--accent-ink);font-weight:600}
.list{display:flex;flex-direction:column;border-top:1px solid var(--line)}
.list.grid{display:grid;grid-template-columns:repeat(auto-fill,minmax(190px,1fr));gap:12px;border-top:0}
.row{display:flex;align-items:center;gap:12px;padding:10px 12px;border-bottom:1px solid var(--line);border-radius:8px;transition:background .15s}
.list.grid .row{flex-direction:column;align-items:flex-start;border:1px solid var(--line);background:var(--bg);padding:14px}
.row:hover{background:var(--hover)}
.item{flex:1;min-width:0;display:flex;align-items:center;gap:12px;text-decoration:none;color:inherit}
.list.grid .item{width:100%}
.icon{width:34px;height:34px;border-radius:8px;display:inline-flex;align-items:center;justify-content:center;background:var(--pill);color:var(--accent);font-weight:700;font-size:14px;flex-shrink:0}
.icon.file{color:var(--muted)}
.name{flex:1;min-width:0;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;font-weight:500}
.tag{font-size:12px;color:var(--muted);white-space:nowrap;flex-shrink:0}
.star{border:0;background:transparent;color:var(--muted);cursor:pointer;font-size:18px;line-height:1;padding:6px;border-radius:999px;flex-shrink:0}
.star:hover{background:var(--pill)}
.star.on{color:var(--star)}
.empty{padding:44px 16px;text-align:center;color:var(--muted)}
.hidden{display:none!important}
.bottom-nav{display:none;position:sticky;bottom:0;background:var(--surface);border-top:1px solid var(--line);padding:6px 8px;justify-content:space-around;z-index:10}
.bottom-nav .nav-btn{flex-direction:column;gap:2px;padding:6px 12px;font-size:11px;border-radius:12px}
footer{padding:16px;text-align:center;color:var(--muted);font-size:12px}
@media (max-width:720px){.shell{padding:8px;gap:0}.sidebar{display:none}.bottom-nav{display:flex}main{border-radius:12px;padding:14px}}
</style>
<header class="topbar">
  <div class="brand"><span class="brand-dot" aria-hidden="true"></span><span>SSMCP</span></div>
  <label class="search-pill" aria-label="筛选资源">
    <span aria-hidden="true">⌕</span>
    <input id="q" type="search" placeholder="在 SSMCP 中搜索资源…">
  </label>
</header>
<div class="shell">
  <nav class="sidebar" aria-label="导航">
    <button class="nav-btn active" data-tab="home" type="button">首页</button>
    <button class="nav-btn" data-tab="starred" type="button">已加星标</button>
    <button class="nav-btn" data-tab="shared" type="button">与我共享</button>
    <button class="nav-btn" data-tab="resources" type="button">资源</button>
  </nav>
  <main>
    <div class="header">
      <div><h1>"#,
    );
    write_escaped(&mut body, title);
    let _ = write!(
        body,
        r#"</h1><div class="meta"><span class="badge">目录 {dir_count}</span><span class="badge">文件 {file_count}</span></div></div>
      <div class="view-toggle" role="group" aria-label="视图切换">
        <button id="view-list" class="active" type="button">列表</button>
        <button id="view-grid" type="button">网格</button>
      </div>
    </div>"#
    );
    if links.is_empty() {
        body.push_str(r#"<div class="empty">暂无可访问的资源</div>"#);
    } else {
        body.push_str(r#"<div class="list" id="share-list">"#);
        for (href, name, directory, size) in links {
            let icon_cls = if directory { "icon" } else { "icon file" };
            let icon_txt = if directory { "📁" } else { "📄" };
            let (tag, title_attr) = if directory {
                ("目录".to_owned(), String::new())
            } else {
                match size {
                    Some(n) => (human_size(n), format!(r#" title="{n} B""#)),
                    None => ("文件".to_owned(), String::new()),
                }
            };
            body.push_str(r#"<div class="row" data-name=""#);
            let lower = name.to_lowercase();
            write_escaped(&mut body, &lower);
            body.push_str(r#"" data-href=""#);
            write_escaped(&mut body, &href);
            body.push_str(r#""><a class="item" href=""#);
            write_escaped(&mut body, &href);
            let _ = write!(
                body,
                r#""><span class="{icon_cls}" aria-hidden="true">{icon_txt}</span><span class="name">"#
            );
            write_escaped(&mut body, &name);
            let _ = write!(
                body,
                r#"</span><span class="tag"{title_attr}>{tag}</span></a><button class="star" type="button" aria-label="星标">☆</button></div>"#
            );
        }
        body.push_str("</div>");
        let _ = write!(
            body,
            r#"<div id="empty-filter" class="empty hidden" data-has-filter="{show_filter}">没有匹配的项目</div>"#
        );
    }
    body.push_str(
        r##"</main>
</div>
<nav class="bottom-nav" aria-label="底部导航">
  <button class="nav-btn active" data-tab="home" type="button">首页</button>
  <button class="nav-btn" data-tab="starred" type="button">已加星标</button>
  <button class="nav-btn" data-tab="shared" type="button">与我共享</button>
  <button class="nav-btn" data-tab="resources" type="button">资源</button>
</nav>
<footer>Powered by SSMCP</footer>
<script>(function(){
var KEY="ssmcp_starred_v1",starred=new Set();
try{JSON.parse(localStorage.getItem(KEY)||"[]").forEach(function(h){starred.add(h);});}catch(e){}
function save(){try{localStorage.setItem(KEY,JSON.stringify(Array.from(starred)));}catch(e){}}
var q=document.getElementById("q"),list=document.getElementById("share-list"),empty=document.getElementById("empty-filter");
var rows=list?[].slice.call(list.querySelectorAll(".row")):[],tab="home";
function syncStars(){rows.forEach(function(r){var b=r.querySelector(".star"),on=starred.has(r.dataset.href);b.classList.toggle("on",on);b.textContent=on?"★":"☆";});}
function render(){
  var v=(q&&q.value||"").trim().toLowerCase(),shown=0;
  rows.forEach(function(r){
    var ok=(!v||r.dataset.name.indexOf(v)!==-1)&&(tab!=="starred"||starred.has(r.dataset.href));
    r.classList.toggle("hidden",!ok);if(ok)shown++;
  });
  if(empty){empty.classList.toggle("hidden",shown>0);empty.textContent=tab==="starred"&&!shown?"还没有已加星标的项目":"没有匹配的项目";}
}
rows.forEach(function(r){var b=r.querySelector(".star");b.addEventListener("click",function(e){e.preventDefault();var h=r.dataset.href;if(starred.has(h))starred.delete(h);else starred.add(h);save();syncStars();render();});});
[].slice.call(document.querySelectorAll(".nav-btn")).forEach(function(btn){btn.addEventListener("click",function(){tab=btn.dataset.tab;[].slice.call(document.querySelectorAll(".nav-btn")).forEach(function(b){b.classList.toggle("active",b.dataset.tab===tab);});render();});});
var vl=document.getElementById("view-list"),vg=document.getElementById("view-grid");
if(vl&&vg&&list){vl.onclick=function(){list.classList.remove("grid");vl.classList.add("active");vg.classList.remove("active");};vg.onclick=function(){list.classList.add("grid");vg.classList.add("active");vl.classList.remove("active");};}
if(q){q.addEventListener("input",render);document.addEventListener("keydown",function(e){if(e.key==="/"&&document.activeElement!==q){e.preventDefault();q.focus();}else if(e.key==="Escape"&&document.activeElement===q){q.value="";render();q.blur();}});}
syncStars();render();
})();</script></html>"##,
    );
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
    async fn page_renders_drive_aligned_nav_and_stars() {
        let empty = page("Empty <Root>", Vec::new());
        let html = String::from_utf8(
            to_bytes(empty.into_body(), 1024 * 64)
                .await
                .unwrap()
                .to_vec(),
        )
        .unwrap();
        assert!(html.contains("Empty &lt;Root&gt;"));
        assert!(html.contains("暂无可访问的资源"));
        assert!(html.contains("已加星标"));
        assert!(html.contains("与我共享"));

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
        assert!(html.contains("2.0 KiB"));
        assert!(html.contains(r#"class="star""#));
    }
}
