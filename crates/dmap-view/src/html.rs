//! `dmap map --html` — 데이터와 JS 를 한 파일에. 외부 네트워크·라이브러리 없음.
//! 레이아웃은 squarified treemap (Bruls·Huizing·van Wijk 2000). 입력 순서가 (크기 desc, 이름 asc) 로
//! 고정이라 같은 캐시면 같은 HTML 바이트·같은 좌표.

use crate::{direct, lossy, FILES_LABEL};
use dmap_core::{size::human, Cum, SizeKind, Tree};
use serde::Serialize;

#[derive(Serialize)]
struct J {
    n: String,
    s: u64,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    c: Vec<J>,
    /// 1 = 묶음(직속 파일·기타) — 확대 불가
    #[serde(skip_serializing_if = "is_zero")]
    p: u8,
    /// 1 = 깊이 한계로 하위를 싣지 않음 (serve 면 클릭 시 그 경로로 다시 불러옴)
    #[serde(skip_serializing_if = "is_zero")]
    m: u8,
}

fn is_zero(x: &u8) -> bool {
    *x == 0
}

fn build(t: &Tree, cum: &[Cum], id: u32, depth: u32, min: u64, k: SizeKind) -> J {
    let mut j = J {
        n: lossy(t.name(id)),
        s: cum[id as usize].size(k),
        c: Vec::new(),
        p: 0,
        m: 0,
    };
    if depth == 0 {
        j.m = u8::from(t.children(id).next().is_some());
        return j;
    }
    let mut kids: Vec<(u64, Vec<u8>, Option<u32>)> = t
        .children(id)
        .map(|c| (cum[c as usize].size(k), t.name(c).to_vec(), Some(c)))
        .collect();
    let (ds, df) = direct(t, cum, id, k);
    if df > 0 && ds > 0 {
        kids.push((ds, format!("{FILES_LABEL} {df}").into_bytes(), None));
    }
    kids.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    let (mut rest_n, mut rest_s) = (0u64, 0u64);
    for (s, name, c) in kids {
        if s == 0 {
            continue;
        }
        if s < min {
            rest_n += 1;
            rest_s += s;
            continue;
        }
        j.c.push(match c {
            Some(c) => build(t, cum, c, depth - 1, min, k),
            None => J {
                n: lossy(&name),
                s,
                c: Vec::new(),
                p: 1,
                m: 0,
            },
        });
    }
    if rest_n > 0 {
        j.c.push(J {
            n: format!("(others {rest_n})"),
            s: rest_s,
            c: Vec::new(),
            p: 1,
            m: 0,
        });
    }
    j
}

/// min_ppm: 루트 대비 이 비율(백만분율) 미만 항목은 "(기타)" 로 묶음
#[allow(clippy::too_many_arguments)]
pub fn render(
    t: &Tree,
    cum: &[Cum],
    id: u32,
    depth: u32,
    min_ppm: u64,
    k: SizeKind,
    title_extra: &str,
    nav: &str,
) -> String {
    let total = cum[id as usize].size(k);
    let min = (total as u128 * min_ppm as u128 / 1_000_000) as u64;
    let mut root = build(t, cum, id, depth, min.max(1), k);
    root.n = lossy(&t.path(id));
    let data = json_for_script(&serde_json::to_string(&root).unwrap());
    let title = format!("dmap — {} ({})", root.n, human(total));
    fill(
        TEMPLATE,
        &[
            ("{{TITLE}}", &html_escape(&title)),
            ("{{EXTRA}}", &html_escape(title_extra)),
            ("{{SIZEKIND}}", k.as_str()),
            ("{{NAV}}", nav),
            ("{{DATA}}", &data),
        ],
    )
}

/// 템플릿을 한 번만 훑어 자리표시를 채운다 — 넣은 값은 다시 검사하지 않는다 (값 안의 `{{DATA}}` 등이 치환되지 않음)
pub fn fill(tpl: &str, vals: &[(&str, &str)]) -> String {
    let mut out = String::with_capacity(tpl.len());
    let mut rest = tpl;
    while let Some(i) = rest.find("{{") {
        out.push_str(&rest[..i]);
        let tail = &rest[i..];
        match vals.iter().find(|(k, _)| tail.starts_with(k)) {
            Some((k, v)) => {
                out.push_str(v);
                rest = &tail[k.len()..];
            }
            None => {
                out.push_str("{{");
                rest = &tail[2..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// `<script>` 안에 넣을 JSON: `<` `>` `&` 를 \u 이스케이프 (JSON 값은 같음)
pub fn json_for_script(j: &str) -> String {
    j.replace('<', "\\u003c")
        .replace('>', "\\u003e")
        .replace('&', "\\u0026")
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

const TEMPLATE: &str = r##"<!DOCTYPE html>
<html lang="en"><head><meta charset="utf-8"><title>{{TITLE}}</title>
<meta name="viewport" content="width=device-width,initial-scale=1">
<style>
:root{--bg:#f7f7f5;--fg:#1d1d1f;--mut:#6e6e73;--line:#d2d2d7;--tip:#1d1d1f}
@media (prefers-color-scheme:dark){:root{--bg:#161617;--fg:#f5f5f7;--mut:#a1a1a6;--line:#3a3a3c;--tip:#f5f5f7}}
*{box-sizing:border-box}html,body{margin:0;height:100%;background:var(--bg);color:var(--fg);font:13px/1.4 -apple-system,BlinkMacSystemFont,"Apple SD Gothic Neo",sans-serif}
header{padding:10px 14px;display:flex;gap:12px;align-items:baseline;flex-wrap:wrap;border-bottom:1px solid var(--line)}
h1{font-size:15px;margin:0;font-weight:600}.mut{color:var(--mut)}
#crumb a{color:inherit;text-decoration:none;cursor:pointer}#crumb a:hover{text-decoration:underline}
#map{position:absolute;top:46px;left:0;right:0;bottom:0;margin:8px}
.b{position:absolute;overflow:hidden;border:1px solid var(--bg);border-radius:3px;padding:3px 5px;font-size:12px;color:#fff;cursor:pointer;text-shadow:0 1px 1px rgba(0,0,0,.35)}
.b.p{cursor:default;background-image:repeating-linear-gradient(45deg,rgba(255,255,255,.12) 0 6px,transparent 6px 12px)}
.b .s{opacity:.85;font-variant-numeric:tabular-nums}
.i{position:absolute;border:1px solid rgba(0,0,0,.18);border-radius:2px;pointer-events:none;overflow:hidden;padding:2px 4px;font-size:11px;line-height:1.3;opacity:.92;white-space:nowrap;text-overflow:ellipsis}
#tip{position:fixed;pointer-events:none;background:var(--tip);color:var(--bg);padding:6px 8px;border-radius:6px;font-size:12px;display:none;max-width:520px;word-break:break-all;z-index:9}
</style></head><body>
<header>{{NAV}}<h1 id="crumb"></h1><span class="mut">size: {{SIZEKIND}} · {{EXTRA}} · click = zoom in, click path = back up</span></header>
<div id="map"></div><div id="tip"></div>
<script>
const DATA={{DATA}};
const PAL=["#3b6fd4","#d4623b","#2f9e6e","#9a5bd0","#c9a227","#d0457a","#3a9bb8","#7a8a2e","#a8683a","#5b6bd0"];
function hb(n){const u=["B","KiB","MiB","GiB","TiB"];let i=0;while(n>=1024&&i<u.length-1){n/=1024;i++}return (i?n.toFixed(1):n)+" "+u[i]}
function worst(row,side,sc){let s=0,mx=0,mn=Infinity;for(const r of row){const a=r.s*sc;s+=a;mx=Math.max(mx,a);mn=Math.min(mn,a)}const q=side*side,ss=s*s;return Math.max(q*mx/ss,ss/(q*mn))}
function squarify(items,x,y,w,h){const out=[];let rest=items.filter(d=>d.s>0),tot=rest.reduce((a,d)=>a+d.s,0);
 while(rest.length&&w>0&&h>0){const side=Math.min(w,h),sc=w*h/tot;let row=[rest[0]],i=1;
  while(i<rest.length&&worst(row.concat(rest[i]),side,sc)<=worst(row,side,sc)){row.push(rest[i]);i++}
  const rs=row.reduce((a,d)=>a+d.s,0),thick=rs*sc/side;let o=0;
  for(const d of row){const len=d.s*sc/thick;if(w>=h)out.push([d,x,y+o,thick,len]);else out.push([d,x+o,y,len,thick]);o+=len}
  if(w>=h){x+=thick;w-=thick}else{y+=thick;h-=thick}rest=rest.slice(i);tot-=rs}return out}
const TK=location.protocol.startsWith("http")?new URLSearchParams(location.search).get("t"):null;
function jp(a){let p=a[0];for(const n of a.slice(1))p=p.endsWith("/")?p+n:p+"/"+n;return p}
const map=document.getElementById("map"),tip=document.getElementById("tip"),crumb=document.getElementById("crumb");let stack=[DATA];
function draw(){const cur=stack[stack.length-1];map.style.top=document.querySelector("header").offsetHeight+"px";map.innerHTML="";const W=map.clientWidth,H=map.clientHeight;
 crumb.innerHTML="";if(TK&&DATA.n!=="/"){const u=document.createElement("a");u.textContent="↑ up  ";u.title="Reload from the parent folder";u.onclick=()=>{const p=DATA.n.replace(/\/[^\/]*$/,"")||"/";location.href="/?t="+encodeURIComponent(TK)+"&path="+encodeURIComponent(p)};crumb.appendChild(u)}stack.forEach((n,i)=>{const a=document.createElement("a");a.textContent=(i&&!stack[i-1].n.endsWith("/")?" / ":i?" ":"")+n.n;a.onclick=()=>{stack=stack.slice(0,i+1);draw()};crumb.appendChild(a)});
 crumb.appendChild(document.createTextNode(" — "+hb(cur.s)));
 squarify(cur.c||[],0,0,W,H).forEach(([d,x,y,w,h],k)=>{const e=document.createElement("div");e.className="b"+(d.p?" p":"");
  Object.assign(e.style,{left:x+"px",top:y+"px",width:w+"px",height:h+"px",background:PAL[k%PAL.length]});
  if(w>60&&h>28)e.innerHTML="<div></div><div class=s></div>",e.firstChild.textContent=d.n,e.lastChild.textContent=hb(d.s)+" · "+(100*d.s/cur.s).toFixed(1)+"%";
  const top=(w>60&&h>28)?36:3;if(d.c&&w>40&&h>top+18){squarify(d.c,3,top,w-8,h-top-4).forEach(([g,gx,gy,gw,gh])=>{if(gw<3||gh<3)return;const i=document.createElement("div");i.className="i";Object.assign(i.style,{left:gx+"px",top:gy+"px",width:gw+"px",height:gh+"px"});if(gw>64&&gh>30)i.textContent=g.n+" "+hb(g.s);e.appendChild(i)})}
  e.onmousemove=ev=>{tip.style.display="block";tip.style.left=Math.min(ev.clientX+12,innerWidth-530)+"px";tip.style.top=(ev.clientY+12)+"px";tip.textContent=jp(stack.map(n=>n.n).concat(d.n))+"\n"+hb(d.s)+(d.m?(TK?"\nclick = reload from this folder":"\ndeeper: run dmap map on this path"):"")};
  e.onmouseleave=()=>tip.style.display="none";
  if(d.c)e.onclick=()=>{stack.push(d);tip.style.display="none";draw()};else if(d.m&&TK){e.style.cursor="zoom-in";e.onclick=()=>{location.href="/?t="+encodeURIComponent(TK)+"&path="+encodeURIComponent(jp(stack.map(n=>n.n).concat(d.n)))}}map.appendChild(e)})}
addEventListener("resize",draw);draw();
</script></body></html>
"##;

#[cfg(test)]
mod t {
    use super::*;
    #[test]
    fn fill_once() {
        let out = fill(
            "<title>{{A}}</title>{{B}}{{x",
            &[("{{A}}", "{{B}}"), ("{{B}}", "\"><b>")],
        );
        assert_eq!(out, "<title>{{B}}</title>\"><b>{{x");
        assert_eq!(
            json_for_script(r#"{"n":"</script><a&b>"}"#),
            r#"{"n":"\u003c/script\u003e\u003ca\u0026b\u003e"}"#
        );
    }
}
