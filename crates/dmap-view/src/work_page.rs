//! `dmap serve` 의 작업 화면(/work). 데이터는 브라우저가 `/api/work` 로 받아 DOM(textContent)으로만 그린다.

/// `nav` = 서버가 만든 상단 막대 HTML(신뢰), `tok` = hex 토큰
pub fn render(nav: &str, tok: &str) -> String {
    crate::html::fill(TEMPLATE, &[("{{NAV}}", nav), ("{{TOK}}", tok)])
}

const TEMPLATE: &str = r##"<!DOCTYPE html>
<html lang="en"><head><meta charset="utf-8"><title>dmap — work</title>
<meta name="viewport" content="width=device-width,initial-scale=1">
<style>
/* VOICE work tool, conclusion first · IDEA worktree ledger · COLOUR dark green base, lime=ready, grey-teal=active, coral=hold */
:root{color-scheme:light dark;--bg:#fff;--ink:#10201c;--mut:#4b5d58;--line:#e3e9e7;--soft:#f3f6f5;--g:#00463c;--rdy:#c8f05a;--rdyd:#3f6f00;--kp:#8fb3aa;--hd:#ff6f59;--hdd:#a3260f}
@media (prefers-color-scheme:dark){:root{--bg:#0f1715;--ink:#e8efec;--mut:#9fb2ac;--line:#24322e;--soft:#16211e;--rdyd:#b5e35a;--hdd:#ff8f7c}}
*{box-sizing:border-box;min-width:0}
body{margin:0;background:var(--bg);color:var(--ink);font:15px/1.5 -apple-system,BlinkMacSystemFont,"Apple SD Gothic Neo",sans-serif;overflow-x:clip}
header.top{padding:10px max(4vw,14px);border-bottom:1px solid var(--line)}
.hero{background:var(--g);color:#fff;padding:32px max(4vw,14px) 28px}
.wrap{max-width:1240px;margin:0 auto;display:flex;flex-direction:column;gap:22px}
.hero h1{margin:0;font-size:clamp(28px,4vw,42px);line-height:1.08;letter-spacing:-.02em;text-wrap:balance}
.hero p{margin:6px 0 0;color:#cfe3dc}
.figs{display:grid;grid-template-columns:repeat(auto-fit,minmax(11em,1fr));border-top:1px solid #2f6b5f;border-bottom:1px solid #2f6b5f}
.fig{padding:14px 16px 14px 0;display:flex;flex-direction:column;gap:2px}
.fig+.fig{padding-left:16px;border-left:1px solid #2f6b5f}
.fig .k{display:flex;gap:8px;align-items:center;color:#e6f5c8;font-size:14px}.fig .v{font-size:30px;font-weight:700;white-space:nowrap;font-variant-numeric:tabular-nums}.fig .n{color:#cfe3dc;font-size:13px}
.sw{width:12px;height:12px;border-radius:2px;display:inline-block}
.bars{display:grid;grid-template-columns:minmax(8em,190px) minmax(0,1fr) auto;gap:8px 14px;align-items:center}
.bars .track{display:flex;gap:2px;height:28px}.bars .track div:first-child{border-radius:4px 0 0 4px}.bars .track div:last-child{border-radius:0 4px 4px 0}
.bars .lab{font-size:14px}.bars .num{font-size:13px;white-space:nowrap;text-align:right;color:#cfe3dc}
main{padding:24px max(4vw,14px) 40px}
.tools{display:flex;flex-wrap:wrap;gap:8px;align-items:center}
.chip{min-height:40px;padding:0 14px;border-radius:20px;border:1px solid var(--line);background:var(--bg);color:var(--ink);font:inherit;font-size:14px;cursor:pointer}
.chip.on{background:var(--g);border-color:var(--g);color:#fff}
.tools input{min-height:40px;padding:0 12px;border:1px solid var(--line);border-radius:20px;font:inherit;font-size:16px;background:var(--bg);color:var(--ink);width:min(280px,100%)}
.cols{display:flex;flex-wrap:wrap;gap:24px;align-items:flex-start}
.list{flex:999 1 860px;overflow-x:auto}
table{border-collapse:separate;border-spacing:0;width:100%;font-size:14px;min-width:860px;table-layout:fixed}
th{font-weight:500;color:var(--mut);text-align:left;padding:8px 10px;border-bottom:1px solid var(--ink);white-space:nowrap;font-size:13px;cursor:pointer}
td{padding:10px;border-bottom:1px solid var(--line);vertical-align:top}
tr.row{cursor:pointer}tr.row:hover td{background:var(--soft)}tr.sel td{background:var(--soft)}
.r{text-align:right;white-space:nowrap;font-variant-numeric:tabular-nums}
.pill{display:inline-block;padding:2px 9px;border-radius:11px;font-size:12.5px;font-weight:700;white-space:nowrap}
.p-ready{background:#e2f6b0;color:#234a00}.p-active{background:#dfe9e6;color:#1f4f45}.p-hold{background:#ffe1db;color:#8a1d0b}.p-review{background:#e8e4f7;color:#3d2f7a}
.mono{font-family:ui-monospace,Menlo,monospace;font-size:12.5px;color:var(--mut);overflow-wrap:anywhere}
.sub{font-size:13px;color:var(--mut)}
.why-hold{color:var(--hdd);font-weight:500}
.side{flex:1 1 320px;display:flex;flex-direction:column;gap:14px;position:sticky;top:10px}
.card{border:1px solid var(--line);border-radius:10px;padding:14px 16px;display:flex;flex-direction:column;gap:8px}
.card h3{margin:0;font-size:18px}
.kv{display:grid;grid-template-columns:6.5em minmax(0,1fr);gap:6px 12px;font-size:14px}.kv>div:nth-child(odd){color:var(--mut)}
.warn{background:#fff3f0;border:1px solid #f3c3b8;border-radius:8px;padding:10px 12px;color:#8a1d0b;font-size:14px}
@media (prefers-color-scheme:dark){.warn{background:#2a1714;border-color:#5a2a22;color:#ffb3a6}}
.plan{background:#e6f5c8;color:#00463c;border-radius:10px;padding:16px 18px;display:flex;flex-wrap:wrap;gap:10px 18px;align-items:center}
.plan code{background:#fff;padding:8px 10px;border-radius:6px;font-size:13px;overflow-wrap:anywhere;color:#10201c}
.plan button{min-height:40px;padding:0 16px;border:0;border-radius:6px;background:#00463c;color:#fff;font:inherit;cursor:pointer}
.more{margin:8px 0 0;font-size:14px;color:var(--mut)}
#state{padding:40px max(4vw,14px);color:var(--mut)}
</style></head><body>
<header class="top">{{NAV}}</header>
<div id="state">Collecting worktree info… (first run checks git state: 10–20s; after that about 1s)</div>
<div id="app" hidden>
<section class="hero"><div class="wrap">
<div><h1 id="h1"></h1><p id="sub"></p></div>
<div class="figs" id="figs"></div>
<div class="bars" id="bars"></div>
</div></section>
<main><div class="wrap">
<div class="tools" id="tools"><input id="q" type="search" placeholder="Find name, branch, issue" aria-label="Find"></div>
<div class="cols">
<div class="list"><table><thead><tr>
<th data-k="verdict" style="width:76px">Verdict</th><th data-k="name" style="width:20%">Work · branch</th><th style="width:21%">Issue · PR</th><th style="width:17%">Sessions</th><th data-k="size" class="r" style="width:118px">Size ▼</th><th data-k="last_active" class="r" style="width:64px">Active</th><th style="width:15%">Reasons</th>
</tr></thead><tbody id="tb"></tbody></table><p class="more" id="more"></p></div>
<aside class="side"><div class="card" id="detail"><h3>Pick a worktree</h3><div class="sub">Click a row to see that worktree in full here.</div></div>
<div id="extras"></div></aside>
</div>
<div class="plan"><b style="font-size:18px">Clean up from the terminal: review the plan, then apply</b><code id="cmd">dmap plan work -o ~/work-plan.json # review, then: dmap apply ~/work-plan.json --yes</code><button id="copy" type="button">Copy command</button><span id="copied" class="sub"></span></div>
</div></main>
</div>
<script>
{
const TOK="{{TOK}}";
const V={ready:["Ready","p-ready","var(--rdy)"],active:["Active","p-active","var(--kp)"],hold:["Hold","p-hold","var(--hd)"],review:["Review","p-review","#b9aef0"]};
const ORDER={ready:0,review:1,active:2,hold:3};
let D=null,HOME="",filt="all",sortK="size",q="",sel=null;
const $=id=>document.getElementById(id);
function el(t,a,...c){const e=document.createElement(t);for(const k in a||{}){if(k==="class")e.className=a[k];else if(k==="style")e.style.cssText=a[k];else if(k.startsWith("on"))e[k]=a[k];else e.setAttribute(k,a[k])}for(const x of c.flat()){if(x==null||x===false)continue;e.append(x.nodeType?x:document.createTextNode(String(x)))}return e}
function hb(n){const u=["B","KiB","MiB","GiB","TiB"];let i=0;while(n>=1024&&i<u.length-1){n/=1024;i++}return (i?n.toFixed(1):n)+" "+u[i]}
function ago(t){if(!t)return "-";const s=D.now-t,d=Math.floor(s/86400);if(s<3600)return Math.max(0,Math.floor(s/60))+"m";if(d<1)return Math.floor(s/3600)+"h";if(d<14)return d+"d";if(d<60)return Math.floor(d/7)+"w";if(d<730)return Math.floor(d/30)+"mo";return Math.floor(d/365)+"y"}
function tl(p){return p&&HOME&&p.startsWith(HOME)?"~"+p.slice(HOME.length):(p||"")}
function nourl(s){return (s||"").replace(/https?:\/\/\S+/g,"(link)")}
function pill(v){const x=V[v]||[v,"",""];return el("span",{class:"pill "+x[1]},x[0])}
function sum(a,f){return a.reduce((s,x)=>s+f(x),0)}
function hero(){
 const W=D.worktrees,by=v=>W.filter(u=>u.verdict===v),rd=by("ready");
 $("h1").textContent=rd.length?rd.length+" worktree"+(rd.length>1?"s":"")+" safe to delete, "+hb(sum(rd,u=>u.size)):"No worktrees to clean up right now";
 $("sub").textContent=W.length+" worktrees · "+hb(sum(W,u=>u.size))+" — judged from commits, PRs, issues and Claude session logs. As of "+new Date(D.now*1000).toLocaleString("en-US");
 const f=$("figs");f.replaceChildren();
 for(const v of ["ready","active","hold"]){const a=by(v);f.append(el("div",{class:"fig"},el("div",{class:"k"},el("span",{class:"sw",style:"background:"+V[v][2]}),V[v][0]),el("div",{class:"v"},hb(sum(a,u=>u.size))),el("div",{class:"n"},a.length+" items")))}
 f.append(el("div",{class:"fig"},el("div",{class:"k"},"Of which build output"),el("div",{class:"v"},hb(sum(W,u=>sum(u.artifacts,x=>x[1])))),el("div",{class:"n"},"node_modules · target · build")));
 const R={};for(const u of W){const r=R[u.repo]||(R[u.repo]={n:0,s:0,ready:0,active:0,hold:0});r.n++;r.s+=u.size;r[u.verdict]=(r[u.verdict]||0)+u.size}
 let rows=Object.entries(R).sort((a,b)=>b[1].s-a[1].s);const top=rows.slice(0,5),rest=rows.slice(5);
 if(rest.length){const o={n:0,s:0,ready:0,active:0,hold:0};for(const[,r]of rest)for(const k in o)o[k]+=r[k]||0;top.push([rest.length+" more repos",o])}
 const mx=Math.max(1,...top.map(x=>x[1].s)),b=$("bars");b.replaceChildren();
 for(const[name,r]of top){const tr=el("div",{class:"track",style:"width:"+Math.max(.6,100*r.s/mx)+"%"});
  for(const v of ["ready","active","hold"])if(r[v]>0)tr.append(el("div",{style:"background:"+V[v][2]+";width:"+(100*r[v]/r.s)+"%",title:V[v][0]+" "+hb(r[v])}));
  b.append(el("div",{class:"lab"},tl(name).split("/").pop()||name,el("span",{style:"color:#9cc3b8"}," ("+r.n+")")),el("div",{},tr),el("div",{class:"num"},hb(r.s)+(r.ready?" · "+hb(r.ready)+" ready":"")))}
}
function tools(){
 const t=$("tools");t.querySelectorAll(".chip").forEach(c=>c.remove());const W=D.worktrees;
 const cs=[["all","All "+W.length]].concat(["ready","active","hold"].map(v=>[v,V[v][0]+" "+W.filter(u=>u.verdict===v).length]));
 cs.reverse().forEach(([k,l])=>t.prepend(el("button",{type:"button",class:"chip"+(filt===k?" on":""),onclick:()=>{filt=k;tools();table()}},l)));
}
function issueCell(u){const c=el("td",{});
 for(const i of u.issues)c.append(el("div",{},el("b",{},i.key)," ",i.summary?nourl(i.summary).slice(0,40):"",i.status?el("span",{class:"sub"}," · "+i.status):""));
 if(u.pr)c.append(el("div",{class:"sub"},"PR #"+u.pr.number+" "+({MERGED:"merged",OPEN:"open",CLOSED:"closed"}[u.pr.state]||u.pr.state)));
 if(!u.issues.length&&!u.pr)c.append(el("span",{class:"sub"},u.pr_checked?"no PR":"-"));return c}
function table(){
 let W=D.worktrees.filter(u=>filt==="all"||u.verdict===filt);
 if(q){const s=q.toLowerCase();W=W.filter(u=>(u.name+" "+u.branch+" "+u.issues.map(i=>i.key+" "+i.summary).join(" ")).toLowerCase().includes(s))}
 const cmp={size:(a,b)=>b.size-a.size,last_active:(a,b)=>b.last_active-a.last_active,name:(a,b)=>a.name.localeCompare(b.name),verdict:(a,b)=>ORDER[a.verdict]-ORDER[b.verdict]||b.size-a.size}[sortK];
 W=W.slice().sort((a,b)=>cmp(a,b)||a.path.localeCompare(b.path));
 const tb=$("tb");tb.replaceChildren();const lim=200;
 for(const u of W.slice(0,lim)){const s=u.sessions[0];
  const tr=el("tr",{class:"row"+(sel===u.path?" sel":""),onclick:()=>{sel=u.path;detail(u);table()}},
   el("td",{},pill(u.verdict)),
   el("td",{},el("div",{style:"font-weight:700"},u.name),el("div",{class:"mono"},u.branch||(u.prunable?"folder missing":"detached"))),
   issueCell(u),
   el("td",{},s?[el("div",{},u.sessions.length+" session"+(u.sessions.length>1?"s":"")),el("div",{class:"sub"},"“"+nourl(s.title&&s.title!==u.name?s.title:s.first_prompt).slice(0,40)+"”")]:el("span",{class:"sub"},"none")),
   el("td",{class:"r"},el("div",{style:"font-weight:700"},hb(u.size)),u.artifacts[0]?el("div",{class:"sub"},u.artifacts[0][0]+" "+hb(u.artifacts[0][1])):""),
   el("td",{class:"r"},ago(u.last_active)),
   el("td",{class:u.verdict==="hold"?"why-hold":"sub",style:"font-size:13px"},u.reasons.slice(0,2).map(r=>r.replace(/\s*\(.*$/,"")).join(" · ")));
  tb.append(tr)}
 $("more").textContent=W.length>lim?"… "+(W.length-lim)+" more (narrow with Find)":W.length+" items";
}
function detail(u){const g=u.git,c=$("detail");c.replaceChildren();
 c.append(el("div",{style:"display:flex;gap:10px;align-items:center;flex-wrap:wrap"},pill(u.verdict),el("h3",{},u.name),el("b",{style:"margin-left:auto"},hb(u.size))));
 const kv=el("div",{class:"kv"});const row=(k,v)=>kv.append(el("div",{},k),el("div",{},v));
 row("path",el("span",{class:"mono"},tl(u.path)));row("repo",el("span",{class:"mono"},tl(u.repo)));
 row("branch",el("span",{class:"mono"},u.branch||"(detached)",u.locked!=null?" · locked":""));
 row("git","uncommitted "+(g.dirty??"unknown")+" · upstream "+(g.ahead==null?"none":"+"+g.ahead)+" · on remote "+(g.on_remote?"yes":"no")+" · since base "+(g.since_base??"?")+" · last commit "+ago(g.head_time)+" ago");
 if(u.pr)row("PR","#"+u.pr.number+" "+u.pr.state+" — "+u.pr.title);
 for(const i of u.issues)row("issue",i.key+" "+(i.summary||"(not fetched)")+(i.status?" ["+i.status+"]":""));
 row("size",hb(u.size)+" · "+u.files.toLocaleString()+" files");
 for(const a of u.artifacts)row("artifact",a[0]+" "+hb(a[1])+" ("+a[2]+" dirs)");
 for(const s of u.sessions.slice(0,5))row("session",[el("div",{},s.id.slice(0,8)+" · "+s.user_msgs+" msgs · "+ago(s.last_ts)+" ago"+(s.via==="branch"?" · same branch":"")),el("div",{class:"sub"},nourl(s.title||s.first_prompt).slice(0,90))]);
 if(!u.sessions.length)row("session","none");
 c.append(kv);
 if(g.ignored_src&&g.ignored_src.length)c.append(el("div",{class:"warn"},el("b",{},g.ignored_src.length+" hand-written files hidden from git status"),el("div",{class:"mono"},g.ignored_src.slice(0,4).join("\n"))));
 c.append(el("div",{class:u.verdict==="hold"?"why-hold":"sub"},"Reasons: "+u.reasons.join(" · ")));
}
function extras(){const x=$("extras");x.replaceChildren();
 const box=(title,list,note)=>{if(!list.length)return;const rd=list.filter(e=>e.verdict==="ready");
  const c=el("div",{class:"card"},el("div",{style:"display:flex;justify-content:space-between;gap:10px"},el("b",{},title),el("b",{},hb(sum(list,e=>e.size)))));
  for(const e of list.slice(0,3))c.append(el("div",{style:"display:flex;justify-content:space-between;gap:10px;font-size:14px"},el("span",{},tl(e.name).slice(0,34)),el("span",{class:"sub",style:"white-space:nowrap"},hb(e.size)+" · "+ago(e.last)+" ago")));
  c.append(el("div",{class:"sub"},(rd.length?"Ready "+rd.length+" · "+hb(sum(rd,e=>e.size))+". ":"")+note));x.append(c)};
 box("VM · disk images",D.vms,"Not judged automatically; review only.");
 box("Downloads",D.downloads,"Older than 90 days are cleanup candidates.");
 box("Orphaned session logs",D.session_orphans,"Claude sessions whose work folder is gone.");
}
document.querySelectorAll("th[data-k]").forEach(th=>th.onclick=()=>{sortK=th.dataset.k;document.querySelectorAll("th[data-k]").forEach(h=>h.textContent=h.textContent.replace(" ▼",""));th.textContent+=" ▼";table()});
$("q").oninput=e=>{q=e.target.value;table()};
$("copy").onclick=()=>{navigator.clipboard.writeText($("cmd").textContent).then(()=>$("copied").textContent="Copied",()=>$("copied").textContent="Select and copy it manually")};
fetch("/api/work?t="+TOK).then(r=>{if(!r.ok)throw new Error("HTTP "+r.status);return r.json()}).then(d=>{D=d;HOME=d.home||"";$("state").hidden=true;$("app").hidden=false;hero();tools();table();extras()}).catch(e=>{$("state").textContent="Failed to load: "+e.message});
}
</script></body></html>
"##;
