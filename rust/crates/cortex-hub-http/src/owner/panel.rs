//! The panel's routes of scripts/cortex_hub.py: the page shell and its views, each cortex's own host and `/v/<cortex>/`
//! panel, `/api/vaults`, the review lists, the memory folders, `/ca.crt` and the installable-app files.
use super::{first, json_object, truthy as py_truthy, Owner, Req, Resp};
use crate::pages::{parse_qs, quote, unquote};
use cortex_hub::users;
use cortex_mcp::bridge_views;
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};

/// The views one shell serves; the client picks which to draw.
const VIEWS: [&str; 10] = [
    "/",
    "/agents",
    "/activity",
    "/health",
    "/wall",
    "/review",
    "/forum",
    "/whats-new",
    "/connect",
    "/people",
];
const PAGE: &str = include_str!("../assets/page.html");
const CREDIT: &str = include_str!("../assets/credit.html");
const ORGANIC: &str = include_str!("../assets/organic.html");
/// Two more views for the panel's view selector, next to 2D orbit and 3D sphere: Nebula and Tend, drawn by the hub's
/// own pages inside the panel's stage. The panel itself is the vault's file, untouched.
const VIEW_TABS: &str = "<script>(function(){var r=document.documentElement;var isEmb=window.top!==window||new URLSearchParams(location.search).has('embed');var TH='<span class=\"ti ti-sun\" aria-hidden=\"true\"><svg width=\"14\" height=\"14\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"currentColor\" stroke-width=\"2\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><circle cx=\"12\" cy=\"12\" r=\"4\"/><path d=\"M12 2v2M12 20v2M4.93 4.93l1.41 1.41M17.66 17.66l1.41 1.41M2 12h2M20 12h2M6.34 17.66l-1.41 1.41M19.07 4.93l-1.41 1.41\"/></svg></span><span class=\"ti ti-moon\" aria-hidden=\"true\"><svg width=\"14\" height=\"14\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"currentColor\" stroke-width=\"2\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><path d=\"M21 12.79A9 9 0 1 1 11.21 3 7 7 0 0 0 21 12.79z\"/></svg></span>';function curTheme(){return r.dataset.theme==='light'?'light':(r.dataset.theme==='dark'?'dark':(matchMedia('(prefers-color-scheme: light)').matches?'light':'dark'))}try{var qt=new URLSearchParams(location.search).get('theme');var st0=qt||(function(){var a=localStorage.getItem('cortex-theme');if(a==='light'||a==='dark')return a;var b=JSON.parse(localStorage.getItem('cortex-hub:theme'));return(b==='light'||b==='dark')?b:null})();if(st0==='light'||st0==='dark')r.dataset.theme=st0}catch(e){}var s=document.getElementById('v-sphere'),o=document.getElementById('v-orbit'),c=document.getElementById('sphere');var frMap={},btn={},act=null,ld=null;function paintThBtn(el){if(!el)return;var t=curTheme();el.dataset.mode=t;if(!el.querySelector('.ti-sun'))el.innerHTML=TH;var tip=t==='light'?'Modo claro · clic para cambiar a modo oscuro':'Modo oscuro · clic para cambiar a modo claro';el.title=tip;el.setAttribute('aria-label',tip)}function syncThemeAll(t){try{localStorage.setItem('cortex-theme',t);localStorage.setItem('cortex-hub:theme',JSON.stringify(t))}catch(e){}paintThBtn(document.getElementById('cortex-uth'));paintThBtn(document.getElementById('theme'));for(var k in frMap){try{if(frMap[k].contentWindow)frMap[k].contentWindow.postMessage({type:'cortex-theme',theme:t},'*')}catch(e){}}}function setAppTheme(t){if(t!=='light'&&t!=='dark')return;if(r.dataset.theme!==t)r.dataset.theme=t;syncThemeAll(t)}var css=document.createElement('style');css.textContent='html.embed #theme,html.embed .hubbar,body.has-uside #theme,body.has-uside .hubbar{display:none!important}body:not(.show-kpi) .tiles,body:not(.show-kpi) #tiles-more{display:none!important}body.embed header{margin-bottom:8px!important;padding:2px 0 0!important}body.embed header h1{display:none}body.embed header .sub{font-size:12px}body.nebula-full .main{grid-template-columns:1fr!important}body.nebula-full #side,body.nebula-full #more-btn,body.nebula-full #legend-btn,body.nebula-full #tb-more,body.nebula-full #layer-chips,body.nebula-full #active-chips,body.nebula-full #play,body.nebula-full .ticker{display:none!important}body.nebula-full .orbit-tools{padding:10px 14px 8px!important;min-height:50px}body.nebula-full .orbit-card{min-height:calc(100vh - 110px)}html.embed body.nebula-full .orbit-card{min-height:calc(100vh - 54px)}.cortex-shell{display:grid;grid-template-columns:224px minmax(0,1fr);min-height:100vh}.cortex-main{min-width:0}.cortex-uside{background:var(--surface,var(--well));padding:18px 12px 16px;display:flex;flex-direction:column;gap:2px;position:sticky;top:0;height:100vh;overflow-y:auto;border-right:1px solid rgba(128,128,128,.12)}.cortex-uside .u-home{text-decoration:none;padding:0 12px 14px;display:grid;gap:2px;color:var(--ink)}.cortex-uside .u-home b{font-size:21px;font-weight:600;letter-spacing:-.015em}.cortex-uside .u-home small{font-size:12px;color:var(--muted)}.cortex-uside .u-grp{font-size:10.5px;font-weight:600;text-transform:uppercase;letter-spacing:.07em;color:var(--muted);padding:10px 12px 4px}.cortex-uside a.u-lk{display:flex;align-items:center;gap:8px;min-height:38px;padding:0 12px;border-radius:12px;color:var(--ink2);font:500 13.5px/1 var(--font-ui,system-ui,sans-serif);text-decoration:none}.cortex-uside a.u-lk:hover{background:var(--hover,var(--well));color:var(--ink)}.cortex-uside a.u-lk[aria-current]{background:var(--selected,var(--well));color:var(--ink)}.cortex-uside .u-vlist{display:grid;gap:2px;padding-left:6px}.cortex-uside .u-vlist a{display:flex;align-items:center;gap:8px;min-height:34px;padding:0 12px;border-radius:10px;color:var(--ink2);font:500 13px/1.2 var(--font-ui,system-ui,sans-serif);text-decoration:none}.cortex-uside .u-vlist a:hover{background:var(--hover,var(--well));color:var(--ink)}.cortex-uside .u-vlist a[aria-current]{background:var(--selected,var(--well));color:var(--ink);font-weight:600}.cortex-uside .u-dot{width:7px;height:7px;border-radius:50%;background:var(--primary,#8B9D83);flex:none}.cortex-uside .u-tools{margin-top:auto;padding-top:14px;display:grid;gap:8px}.cortex-uside .u-cta{display:flex;align-items:center;justify-content:center;min-height:36px;padding:0 14px;border-radius:999px;background:var(--primary);color:var(--on-primary);text-decoration:none;font:500 13px/1 var(--font-ui,system-ui,sans-serif)}.cortex-uside .u-th{background:var(--well);color:var(--ink2);border:0;border-radius:999px;padding:3px 6px;display:inline-flex;align-items:center;gap:2px;cursor:pointer;justify-self:start}.cortex-uside .u-th:hover{color:var(--ink)}.cortex-uside .u-th .ti{display:inline-flex;align-items:center;justify-content:center;width:24px;height:24px;border-radius:999px;opacity:.45}.cortex-uside .u-th[data-mode=\"light\"] .ti-sun,.cortex-uside .u-th[data-mode=\"dark\"] .ti-moon{opacity:1;background:var(--selected,var(--surface));color:var(--ink)}@media(max-width:1120px) and (min-width:861px){.cortex-shell{grid-template-columns:188px minmax(0,1fr)}}@media(max-width:860px){.cortex-shell{grid-template-columns:1fr}.cortex-uside{position:relative;height:auto;flex-direction:row;flex-wrap:wrap;gap:4px 8px;border-right:0;border-bottom:1px solid rgba(128,128,128,.12)}.cortex-uside .u-grp{display:none}.cortex-uside .u-vlist{display:flex;flex-wrap:wrap;padding-left:0}.cortex-uside .u-tools{margin-top:0;padding-top:0;margin-left:auto;display:flex;align-items:center}}';document.head.appendChild(css);var ctrl=document.querySelector('header .controls');if(ctrl){var kb=document.createElement('button');kb.type='button';kb.id='kpi-toggle';kb.textContent='Métricas';kb.title='Mostrar u ocultar tarjetas de métricas';kb.setAttribute('aria-pressed','false');kb.onclick=function(){var on=document.body.classList.toggle('show-kpi');kb.setAttribute('aria-pressed',String(on))};ctrl.appendChild(kb)}if(!isEmb&&/^https?:$/.test(location.protocol)){var m=location.pathname.match(/^\\/v\\/([^\\/]+)\\//),lb=location.hostname.split('.'),hub='',key='';if(m){hub=location.origin;key=decodeURIComponent(m[1])}else if(lb.length>=3&&isNaN(Number(lb[lb.length-1]))){hub=location.protocol+'//'+lb.slice(1).join('.')+(location.port?':'+location.port:'');key=lb[0]}if(hub){document.body.classList.add('has-uside');var side=document.createElement('nav');side.className='cortex-uside';side.setAttribute('aria-label','Cortex hub');var hm=document.createElement('a');hm.className='u-home';hm.href=hub+'/';hm.innerHTML='<b>Cortex</b><small>By MadLeak</small>';side.appendChild(hm);function addGrp(tx){var d=document.createElement('div');d.className='u-grp';d.textContent=tx;side.appendChild(d)}function addLk(tx,href){var a=document.createElement('a');a.className='u-lk';a.textContent=tx;a.href=href;side.appendChild(a);return a}addGrp('Espacio');addLk('Resumen',hub+'/');addGrp('Cortexes');var vlist=document.createElement('div');vlist.className='u-vlist';side.appendChild(vlist);var allA=document.createElement('a');allA.href=hub+'/wall';allA.textContent='Todos a la vez';vlist.appendChild(allA);addLk('Actividad',hub+'/activity');addLk('Revisión',hub+'/review');addLk('Salud',hub+'/health');addLk('Agentes',hub+'/agents');addGrp('Comunidad');addLk('Foro',hub+'/forum');addLk('Novedades',hub+'/whats-new');var tl=document.createElement('div');tl.className='u-tools';var ct=document.createElement('a');ct.className='u-cta';ct.href=hub+'/connect';ct.textContent='Conectar agente';var uth=document.createElement('button');uth.type='button';uth.className='u-th';uth.id='cortex-uth';paintThBtn(uth);uth.onclick=function(){setAppTheme(curTheme()==='dark'?'light':'dark')};tl.append(ct,uth);side.appendChild(tl);var sh=document.createElement('div');sh.className='cortex-shell';var mn=document.createElement('div');mn.className='cortex-main';while(document.body.firstChild)mn.appendChild(document.body.firstChild);sh.append(side,mn);document.body.appendChild(sh);fetch('/api/vaults',{cache:'no-store'}).then(function(rs){return rs.ok?rs.json():null}).then(function(j){for(var i=0;i<((j&&j.vaults)||[]).length;i++){var v=j.vaults[i],va=document.createElement('a');va.href=hub+'/v/'+v.slug+'/';if(v.slug===key||v.name===key)va.setAttribute('aria-current','page');if(v.live){var dt=document.createElement('span');dt.className='u-dot';va.appendChild(dt)}va.appendChild(document.createTextNode(v.name.replace(/ Cortex$/,'')));vlist.appendChild(va)}}).catch(function(){})}}paintThBtn(document.getElementById('theme'));new MutationObserver(function(){syncThemeAll(curTheme())}).observe(r,{attributes:true,attributeFilter:['data-theme']});window.addEventListener('message',function(ev){if(ev.data&&ev.data.type==='cortex-theme')setAppTheme(ev.data.theme)});if(!s||!o||!c)return;var seg=s.parentNode,st=c.parentNode;var VK='cortex-ext-view:'+location.pathname;function syncUrl(v){try{var u=new URL(location.href);if(v)u.searchParams.set('view',v);else u.searchParams.delete('view');history.replaceState(null,'',u.toString())}catch(e){}}function setLayerChips(vis){var els=document.querySelectorAll('.orbit-tools .chip[data-layer]');for(var i=0;i<els.length;i++)els[i].style.display=vis?'':'none'}function ensureLoader(){if(ld)return ld;ld=document.createElement('div');ld.textContent='Cargando\u{2026}';ld.style.cssText='position:absolute;left:50%;top:50%;transform:translate(-50%,-50%);padding:6px 14px;border-radius:999px;background:rgba(32,37,31,.88);color:#E9E8DE;font-size:12px;pointer-events:none;z-index:4';ld.hidden=true;st.appendChild(ld);return ld}function mk(id,label,url){var b=document.createElement('button');b.type='button';b.className='chip';b.id=id;b.setAttribute('aria-pressed','false');b.textContent=label;b.onclick=function(){show(id,url)};seg.appendChild(b);btn[id]=b}function show(id,url){if(getComputedStyle(st).position==='static')st.style.position='relative';document.body.classList.add('nebula-full');var fr=frMap[id];if(!fr){fr=document.createElement('iframe');fr.title='Atlas sináptico';fr.style.cssText='position:absolute;left:0;right:0;bottom:0;top:54px;width:100%;height:calc(100% - 54px);border:0;border-radius:14px;background:var(--page);z-index:2';fr.onload=function(){fr.dataset.ready='1';if(ld&&act===id)ld.hidden=true;try{if(fr.contentWindow)fr.contentWindow.postMessage({type:'cortex-theme',theme:curTheme()},'*')}catch(e){}};st.appendChild(fr);fr.src=url+(url.indexOf('?')>=0?'&':'?')+'theme='+curTheme();frMap[id]=fr}for(var k in frMap)frMap[k].hidden=(k!==id);ensureLoader().hidden=(fr.dataset.ready==='1');act=id;setLayerChips(false);var key=id==='v-nebula'?'nebula':'tend';try{localStorage.setItem(VK,key)}catch(e){}syncUrl(key);for(var b in btn)btn[b].setAttribute('aria-pressed',String(b===id));o.setAttribute('aria-pressed','false');s.setAttribute('aria-pressed','false');syncThemeAll(curTheme())}function hide(){act=null;document.body.classList.remove('nebula-full');setLayerChips(true);for(var k in frMap)frMap[k].hidden=true;if(ld)ld.hidden=true;try{localStorage.removeItem(VK)}catch(e){}syncUrl(null);for(var k in btn)btn[k].setAttribute('aria-pressed','false')}document.addEventListener('click',function(e){if(act!=='v-nebula')return;var b=e.target&&e.target.closest&&e.target.closest('#queries button.replay');if(!b)return;var fr=frMap['v-nebula'];var ba=window.BRAIN_ACTIVITY;if(!fr||!fr.contentWindow||!ba||!Array.isArray(ba.events))return;var li=b.closest('li.q-row'),ul=li&&li.parentNode;var rIdx=ul?Array.prototype.indexOf.call(ul.children,li):-1;var evs=ba.events,recs=evs.map(function(x,i){return x.e==='recall'?i:-1}).filter(function(i){return i>=0}).slice(-8).reverse();if(rIdx<0||rIdx>=recs.length)return;var idx=recs[rIdx],end=evs.length,rq=evs[idx];for(var j=idx+1;j<evs.length;j++){if(evs[j].e==='recall'&&evs[j].s===rq.s){end=j;break}}var part=evs.slice(idx,end).filter(function(x){return x.s===rq.s});fr.contentWindow.postMessage({type:'cortex-replay',events:part},'*')});o.addEventListener('click',hide,true);s.addEventListener('click',hide,true);setInterval(function(){if(act)window.dispatchEvent(new Event('pointermove'))},15000);mk('v-nebula','Nebulosa','organic.html?embed=1');mk('v-tend','Pulso','growth.html?embed=1');var init=null;try{init=new URLSearchParams(location.search).get('view')||localStorage.getItem(VK)}catch(e){}if(init==='nebula')show('v-nebula','organic.html?embed=1');else if(init==='tend')show('v-tend','growth.html?embed=1')})();</script>";
/// Most steps the growth playback simulates, and the wall time it may take.
const GROWTH_STEPS: usize = 80;
const GROWTH_BUDGET: std::time::Duration = std::time::Duration::from_secs(6);
const ACTIVITY_PREFIX: &str = "window.BRAIN_ACTIVITY = ";
/// A vault with activity this recent shows as live.
const LIVE_MINUTES: f64 = 10.0;
/// The only files of a vault the hub serves, relative to its `_brain` folder.
const SERVED: [(&str, &str); 3] = [
    ("Panel.html", "text/html; charset=utf-8"),
    ("state/activity.js", "text/javascript; charset=utf-8"),
    ("generated/orbit.svg", "image/svg+xml"),
];
/// The combined panel's data, served beside a panel of a cortex in an enabled group.
const COMBINED: [&str; 2] = ["combined.json", "combined-activity.json"];

const PWA: [(&str, &[u8], &str); 5] = [
    (
        "/manifest.webmanifest",
        include_bytes!("../assets/manifest.webmanifest"),
        "application/manifest+json",
    ),
    (
        "/sw.js",
        include_bytes!("../assets/sw.js"),
        "text/javascript; charset=utf-8",
    ),
    (
        "/icon.svg",
        include_bytes!("../assets/icon.svg"),
        "image/svg+xml",
    ),
    (
        "/icon-192.png",
        include_bytes!("../assets/icon-192.png"),
        "image/png",
    ),
    (
        "/icon-512.png",
        include_bytes!("../assets/icon-512.png"),
        "image/png",
    ),
];

/// `subdomain`: the label of a vault's own host, Claude Cortex -> claude.
pub fn subdomain(name: &str) -> String {
    let t = name.trim();
    let lower = t.to_lowercase();
    // re.sub(r"\s+cortex$", "", name.strip(), flags=re.I)
    let cut = match lower.strip_suffix("cortex") {
        Some(head) if head.ends_with(char::is_whitespace) => head.trim_end().len(),
        _ => lower.len(),
    };
    let mut out = String::new();
    let mut dash = false;
    for c in lower[..cut].chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            if dash && !out.is_empty() {
                out.push('-');
            }
            dash = false;
            out.push(c);
        } else {
            dash = true;
        }
    }
    if out.is_empty() {
        "cortex".into()
    } else {
        out
    }
}

fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

fn truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|x| x != 0.0),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
    }
}

/// `layer_numbers`: three to five layers, as the vault's config says (three when it does not).
fn layer_numbers(v: &Path) -> Vec<i64> {
    let n = read_json(&v.join("_brain/config.json"))
        .and_then(|c| c.get("layers").cloned())
        .and_then(|n| n.as_i64())
        .filter(|n| (3..=5).contains(n))
        .unwrap_or(3);
    (1..=n).collect()
}

fn activity(v: &Path) -> Vec<Value> {
    let Ok(raw) = std::fs::read(v.join("_brain/state/activity.js")) else {
        return Vec::new();
    };
    let Ok(raw) = String::from_utf8(raw) else {
        return Vec::new();
    };
    let Some(body) = raw.get(ACTIVITY_PREFIX.len()..) else {
        return Vec::new();
    };
    let body = body.trim_end().trim_end_matches(';');
    match serde_json::from_str::<Value>(body) {
        Ok(d) => match d.get("events") {
            Some(Value::Array(l)) => l.clone(),
            _ => Vec::new(),
        },
        Err(_) => Vec::new(),
    }
}

/// `datetime.fromisoformat` for the naive forms the engine writes.
fn parse_iso(s: &str) -> Option<chrono::NaiveDateTime> {
    use chrono::{NaiveDate, NaiveDateTime};
    for f in [
        "%Y-%m-%dT%H:%M:%S%.f",
        "%Y-%m-%d %H:%M:%S%.f",
        "%Y-%m-%dT%H:%M",
    ] {
        if let Ok(d) = NaiveDateTime::parse_from_str(s, f) {
            return Some(d);
        }
    }
    NaiveDate::parse_from_str(s, "%Y-%m-%d")
        .ok()
        .and_then(|d| d.and_hms_opt(0, 0, 0))
}

fn iso_seconds(t: chrono::NaiveDateTime) -> String {
    t.format("%Y-%m-%dT%H:%M:%S").to_string()
}

fn count_where(nodes: &[Value], key: &str, f: impl Fn(&Value) -> bool) -> usize {
    nodes.iter().filter(|n| n.get(key).is_some_and(&f)).count()
}

/// The figures of one vault's card: size by layer and status, and its latest activity.
fn summary(name: &str, v: &Path) -> Map<String, Value> {
    let g = read_json(&v.join("_brain/generated/graph.json")).unwrap_or(json!({}));
    let nodes: Vec<Value> = match g.get("nodes") {
        Some(Value::Array(l)) => l.clone(),
        _ => Vec::new(),
    };
    let mut layers = Map::new();
    for l in layer_numbers(v) {
        layers.insert(
            l.to_string(),
            json!(count_where(&nodes, "layer", |x| x.as_i64() == Some(l)
                || x.as_f64() == Some(l as f64))),
        );
    }
    let mut status = Map::new();
    for s in ["provisional", "seed", "consolidated", "obsolete"] {
        status.insert(
            s.into(),
            json!(count_where(&nodes, "status", |x| x.as_str() == Some(s))),
        );
    }
    let events: Vec<Value> = activity(v).into_iter().filter(Value::is_object).collect();
    let now = chrono::Local::now().naive_local();
    let age_min = |e: &Value| -> Option<f64> {
        let t = parse_iso(e.get("t")?.as_str()?)?;
        Some((now - t).num_microseconds()? as f64 / 1e6 / 60.0)
    };
    // `(age_min(e) or 1e9)`: a missing age and an age of exactly zero both count as ancient
    let age_or_old = |e: &Value| match age_min(e) {
        Some(a) if a != 0.0 => a,
        _ => 1e9,
    };
    let last = events.last();
    let day: Vec<&Value> = events.iter().filter(|e| age_or_old(e) < 1440.0).collect();
    let mut recent = Vec::new();
    for e in events.iter().rev() {
        if e.get("e").and_then(Value::as_str) == Some("activated") {
            continue;
        }
        let what = ["q", "title", "note"]
            .iter()
            .find_map(|k| e.get(*k).filter(|x| truthy(Some(x))).cloned())
            .unwrap_or(json!(""));
        recent.push(json!({"t": e.get("t").cloned().unwrap_or(Value::Null),
            "e": e.get("e").cloned().unwrap_or(Value::Null), "what": what}));
        if recent.len() == 4 {
            break;
        }
    }
    let panel = v.join("_brain/Panel.html");
    let built = std::fs::metadata(&panel)
        .and_then(|m| m.modified())
        .ok()
        .map(|t| iso_seconds(chrono::DateTime::<chrono::Local>::from(t).naive_local()));
    let n_of = |k: &str| {
        day.iter()
            .filter(|e| e.get("e").and_then(Value::as_str) == Some(k))
            .count()
    };
    let mut out = Map::new();
    out.insert("name".into(), json!(name));
    out.insert("slug".into(), json!(quote(name, "/")));
    out.insert(
        "version".into(),
        g.get("version").cloned().unwrap_or(Value::Null),
    );
    out.insert("nodes".into(), json!(nodes.len()));
    out.insert("layers".into(), Value::Object(layers));
    out.insert("status".into(), Value::Object(status));
    out.insert(
        "inbox".into(),
        match g.get("cold") {
            Some(c) if truthy(Some(c)) => c.get("_inbox").cloned().unwrap_or(json!(0)),
            _ => json!(0),
        },
    );
    out.insert("built".into(), built.map_or(Value::Null, Value::from));
    out.insert(
        "seq".into(),
        last.map_or(json!(0), |l| l.get("i").cloned().unwrap_or(json!(0))),
    );
    out.insert(
        "live".into(),
        json!(last.is_some_and(|l| age_or_old(l) < LIVE_MINUTES)),
    );
    out.insert(
        "last".into(),
        last.map_or(Value::Null, |l| l.get("t").cloned().unwrap_or(Value::Null)),
    );
    out.insert(
        "today".into(),
        json!({"recalls": n_of("recall"), "reads": n_of("read"), "used": n_of("used")}),
    );
    out.insert("recent".into(), Value::Array(recent));
    out
}

/// `memory_label`: a project's short name from Claude Code's folder name.
fn memory_label(folder: &str) -> String {
    let parts: Vec<&str> = folder.split(['-', '_']).filter(|x| !x.is_empty()).collect();
    let mut cut = 0;
    for (i, x) in parts.iter().enumerate() {
        let l = x.to_lowercase();
        if l == "users" {
            cut = i + 2;
        } else if [
            "dev",
            "documents",
            "officialrepos",
            "repos",
            "projects",
            "src",
        ]
        .contains(&l.as_str())
        {
            cut = i + 1;
        }
    }
    let label = parts.get(cut..).unwrap_or(&[]).join(" ");
    if label.is_empty() {
        folder.to_string()
    } else {
        label
    }
}

/// Claude Code's memory folders the hub can see (one per project), with how many notes each holds.
pub fn memory_folders(base: &Path) -> Vec<Value> {
    let mut found: Vec<(String, String, usize)> = Vec::new();
    if let Ok(rd) = std::fs::read_dir(base) {
        let mut dirs: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
        dirs.sort();
        for p in dirs {
            let notes = std::fs::read_dir(p.join("memory")).map_or(0, |d| {
                d.flatten()
                    .filter(|f| {
                        let n = f.file_name().to_string_lossy().into_owned();
                        n.ends_with(".md") && n != "MEMORY.md" && f.path().is_file()
                    })
                    .count()
            });
            if notes > 0 {
                let id = p
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned();
                found.push((memory_label(&id), id, notes));
            }
        }
    }
    found.sort_by(|a, b| {
        b.2.cmp(&a.2)
            .then(a.0.to_lowercase().cmp(&b.0.to_lowercase()))
    });
    found
        .into_iter()
        .map(|(label, id, notes)| json!({"id": id, "label": label, "notes": notes}))
        .collect()
}

/// `read_store`: a verdicts file's lines by their id, a later line replacing an earlier one in place.
fn read_store(path: &Path) -> Map<String, Value> {
    let mut have = Map::new();
    if let Ok(text) = std::fs::read_to_string(path) {
        for line in text.lines() {
            if let Ok(d) = serde_json::from_str::<Value>(line) {
                if let Some(id) = d.get("id").and_then(Value::as_str) {
                    have.insert(id.to_string(), d.clone());
                }
            }
        }
    }
    have
}

impl Owner {
    /// Where Strata's verdicts live, one `<vault>.jsonl` each, and progress.json.
    pub(super) fn review_dir(&self) -> PathBuf {
        self.cfg
            .data
            .clone()
            .unwrap_or_else(|| self.cfg.root.join(".cortex-hub"))
            .join("review")
    }

    /// The vault whose own host this request names (claude.cortex.localhost), if any.
    pub(super) fn vault_host(&self, r: &Req) -> Option<(String, PathBuf)> {
        let h = r.hostname();
        let d = self.cfg.domain.as_deref()?;
        if !d.contains('.') || !h.ends_with(&format!(".{d}")) {
            return None;
        }
        let label = &h[..h.len() - d.len() - 1];
        self.visible()
            .into_iter()
            .find(|(n, _)| subdomain(n) == label)
    }

    /// A link to a vault's panel for its scope: `http://claude.cortex.localhost:8790/`.
    pub(super) fn vault_url(&self, name: &str, scope: &str) -> Option<String> {
        let d = if scope == "lan" {
            self.cfg.lan_domain.as_deref()
        } else if !self.cfg.lan {
            self.cfg.domain.as_deref()
        } else {
            None
        };
        d.filter(|d| d.contains('.')).map(|d| {
            format!(
                "{}/",
                self.url(&format!("{}.{d}", subdomain(name)), scope == "lan")
            )
        })
    }

    /// Fast FNV-1a fingerprint of a vault's `.md` notes and `usage.json` for in-memory render caching.
    fn vault_fingerprint(v: &Path) -> u64 {
        fn hash_bytes(h: &mut u64, bytes: &[u8]) {
            for &b in bytes {
                *h ^= b as u64;
                *h = h.wrapping_mul(0x0100_0000_01b3);
            }
        }
        fn hash_meta(h: &mut u64, path: &Path, meta: &std::fs::Metadata) {
            hash_bytes(h, path.to_string_lossy().as_bytes());
            hash_bytes(h, &meta.len().to_le_bytes());
            if let Ok(m) = meta.modified() {
                if let Ok(d) = m.duration_since(std::time::UNIX_EPOCH) {
                    hash_bytes(h, &d.as_secs().to_le_bytes());
                    hash_bytes(h, &d.subsec_nanos().to_le_bytes());
                }
            }
        }
        fn walk(dir: &Path, h: &mut u64) {
            let Ok(rd) = std::fs::read_dir(dir) else {
                return;
            };
            let mut entries: Vec<_> = rd.flatten().collect();
            entries.sort_by_key(|e| e.file_name());
            for e in entries {
                let name = e.file_name();
                let name_s = name.to_string_lossy();
                if name_s == "_brain" || name_s == ".git" {
                    continue;
                }
                let p = e.path();
                let Ok(ft) = e.file_type() else {
                    continue;
                };
                if ft.is_dir() {
                    walk(&p, h);
                } else if ft.is_file() && name_s.ends_with(".md") {
                    if let Ok(meta) = e.metadata() {
                        hash_meta(h, &p, &meta);
                    }
                }
            }
        }
        let mut h = 0xcbf2_9ce4_8422_2325u64;
        walk(v, &mut h);
        let usage = v.join("_brain/state/usage.json");
        if let Ok(meta) = std::fs::metadata(&usage) {
            hash_meta(&mut h, &usage, &meta);
        }
        h
    }

    /// The nebula's data: the layered-region 3D force layout of the vault, laid out once by cortex-viz.
    fn nebula(v: &Path) -> Result<(String, Value, cortex_viz::VizInput), Resp> {
        let vault = cortex_core::vault::load(v).map_err(|e| Resp::text(500, &e.to_string()))?;
        let inp = cortex_viz::VizInput::from_vault(v, &vault);
        let opts = cortex_viz::Options {
            seed: 7,
            iterations: 90,
            ..cortex_viz::Options::default()
        };
        let an = cortex_viz::analysis::analyze(&inp, 7);
        let mut data = cortex_viz::views::force::view3_layered(&inp, &an, &opts);
        // Which way each pair is linked: 1 = lower index links to higher, 2 = the reverse, 3 = both.
        let mut dir: std::collections::BTreeMap<(u64, u64), u64> =
            std::collections::BTreeMap::new();
        for &(from, to) in &inp.links {
            let key = (from.min(to) as u64, from.max(to) as u64);
            *dir.entry(key).or_insert(0) |= if from < to { 1 } else { 2 };
        }
        if let Some(list) = data.get_mut("edges").and_then(Value::as_array_mut) {
            for e in list.iter_mut() {
                let (s, t) = (e["s"].as_u64().unwrap_or(0), e["t"].as_u64().unwrap_or(0));
                if let Some(&d) = dir.get(&(s.min(t), s.max(t))) {
                    // An edge stored as (s, t) with s > t would flip the meaning, so normalise to its own order.
                    e["dir"] = Value::from(if s <= t {
                        d
                    } else {
                        ((d & 1) << 1) | ((d >> 1) & 1)
                    });
                }
            }
        }
        let name = v
            .file_name()
            .map_or(String::new(), |n| n.to_string_lossy().into_owned());
        Ok((name, data, inp))
    }

    /// The page template filled in: `growth` is `null` for the static nebula.
    fn nebula_html(name: &str, data: &Value, growth: &Value) -> String {
        let safe = |v: &Value| v.to_string().replace("</", "<\\/");
        ORGANIC
            .replace("'__NAME__'", &safe(&Value::from(name)))
            .replace("__DATA__", &safe(data))
            .replace("__GROWTH__", &safe(growth))
    }

    /// The organic 3D force view of a vault: cached by vault fingerprint, laid out by cortex-viz when stale.
    fn organic(&self, v: &Path) -> Resp {
        let key = (v.to_path_buf(), false);
        let fp = Self::vault_fingerprint(v);
        if let Ok(cache) = self.nebula_cache.lock() {
            if let Some((cached_fp, html)) = cache.get(&key) {
                if *cached_fp == fp {
                    return Resp::html(200, html.clone());
                }
            }
        }
        let (name, data, _) = match Self::nebula(v) {
            Ok(x) => x,
            Err(r) => return r,
        };
        let page = Self::nebula_html(&name, &data, &Value::Null);
        if let Ok(mut cache) = self.nebula_cache.lock() {
            cache.insert(key, (fp, page.clone()));
        }
        Resp::html(200, page)
    }

    /// The growth playback of a vault: cortex-growth's simulator run on an in-memory copy of its link graph (fixed seed,
    /// bounded steps and time), every step's additions, reinforcements and prunings replayed over the nebula. Reads the
    /// vault, never writes it.
    fn growth(&self, v: &Path) -> Resp {
        let key = (v.to_path_buf(), true);
        let fp = Self::vault_fingerprint(v);
        if let Ok(cache) = self.nebula_cache.lock() {
            if let Some((cached_fp, html)) = cache.get(&key) {
                if *cached_fp == fp {
                    return Resp::html(200, html.clone());
                }
            }
        }
        let (name, data, inp) = match Self::nebula(v) {
            Ok(x) => x,
            Err(r) => return r,
        };
        let labels: Vec<usize> = data["nodes"]
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|n| n["community"].as_u64().unwrap_or(0) as usize)
                    .collect()
            })
            .unwrap_or_default();
        let mut p = cortex_growth::sim::SimParams::new(7, GROWTH_STEPS);
        let n = inp.len();
        let runnable = n >= 2 && labels.len() == n;
        if runnable {
            p.initial = Some((n, inp.edges.iter().map(|&(a, b, _)| (a, b)).collect()));
            p.initial_labels = Some(labels);
        }
        let r3 = |x: f64| (x * 1000.0).round() / 1000.0;
        let (res, trace) = if runnable {
            cortex_growth::sim::run_traced(&p, Some(GROWTH_BUDGET))
        } else {
            (
                cortex_growth::sim::SimResult {
                    params: p.clone(),
                    bands: cortex_growth::GrowthConfig::all_on(p.seed)
                        .homeostasis
                        .bands,
                    steps: Vec::new(),
                },
                cortex_growth::sim::Trace::default(),
            )
        };
        let b = &res.bands;
        let frames: Vec<Value> = res
            .steps
            .iter()
            .zip(&trace.deltas)
            .map(|(s, d)| {
                json!({
                    "step": s.step,
                    "n": s.n,
                    "edges": s.edges,
                    "density": r3(s.density),
                    "gini": r3(s.gini),
                    "q": r3(s.q),
                    "orphans": r3(s.orphans),
                    "new": d.new_nodes.iter().map(|&(i, c)| json!([i, c])).collect::<Vec<_>>(),
                    "add": d.added.iter().map(|&(u, v, w)| json!([u, v, r3(w)])).collect::<Vec<_>>(),
                    "re": d.reinforced.iter().map(|&(u, v, w)| json!([u, v, r3(w)])).collect::<Vec<_>>(),
                    "pr": d.pruned.iter().map(|&(u, v)| json!([u, v])).collect::<Vec<_>>(),
                })
            })
            .collect();
        let growth = json!({
            "seed": p.seed,
            "steps": GROWTH_STEPS,
            "truncated": trace.truncated,
            "bands": {
                "density_max": b.density_max,
                "gini_max": b.gini_max,
                "q_min": b.q_min,
                "orphan_max": b.orphan_max,
            },
            "frames": frames,
        });
        let page = Self::nebula_html(&name, &data, &growth);
        if let Ok(mut cache) = self.nebula_cache.lock() {
            cache.insert(key, (fp, page.clone()));
        }
        Resp::html(200, page)
    }

    fn served(&self, v: &Path, rel: &str) -> Option<Resp> {
        if rel == "organic.html" {
            return Some(self.organic(v));
        }
        if rel == "growth.html" {
            return Some(self.growth(v));
        }
        let (_, ctype) = SERVED.iter().find(|(k, _)| *k == rel)?;
        match std::fs::read(v.join("_brain").join(rel)) {
            Ok(b) if rel == "Panel.html" => {
                let page = String::from_utf8_lossy(&b).replacen(
                    "</body>",
                    &format!("{VIEW_TABS}</body>"),
                    1,
                );
                Some(Resp::new(200, page.into_bytes(), ctype))
            }
            Ok(b) => Some(Resp::new(200, b, ctype)),
            Err(_) if rel == "state/activity.js" => Some(Resp::new(200, "", ctype)),
            Err(_) => None,
        }
    }

    /// `/v/<cortex>/combined.json` and `combined-activity.json`: what the combined panel draws, 404 when the cortex sits
    /// in no enabled group.
    fn combined(&self, r: &Req, v: &Path, rel: &str) -> Resp {
        let shown = self.shown(r);
        let name = v
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let out = match self.bridges_store() {
            Some(store) if shown.contains_key(&name) => {
                if rel == "combined.json" {
                    bridge_views::combined_json(store, &name, &shown, None)
                } else {
                    let since: String = first(&parse_qs(r.query()), "since")
                        .chars()
                        .take(32)
                        .collect();
                    bridge_views::combined_activity(store, &name, &shown, &since)
                }
            }
            _ => None,
        };
        match out {
            Some(v) => Resp::json_utf8(200, &v),
            None => Resp::text(404, "not found"),
        }
    }

    /// The panel's own GET routes; None when the path is none of them.
    pub(super) fn panel_get(&self, r: &Req, path: &str) -> Option<Resp> {
        let shown = self.shown(r);
        if let Some((name, own)) = self.vault_host(r) {
            // an agent's own host: its panel at the root
            if !shown.contains_key(&name) {
                return Some(Resp::text(404, "not found"));
            }
            let rel = if path == "/" || path == "/Panel.html" {
                "Panel.html".to_string()
            } else {
                path.trim_start_matches('/').to_string()
            };
            if COMBINED.contains(&rel.as_str()) {
                return Some(self.combined(r, &own, &rel));
            }
            if let Some(resp) = self.served(&own, &rel) {
                return Some(resp);
            }
            if path == "/login" && self.cfg.key.is_some() {
                let base = self.url(self.domain().unwrap_or("localhost"), false);
                return Some(Resp::redirect(&format!("{base}/login")));
            }
            return Some(Resp::text(404, "not found"));
        }
        if let Some((_, body, ctype)) = PWA.iter().find(|(p, _, _)| *p == path) {
            return Some(Resp::new(200, *body, ctype));
        }
        if path == "/ca.crt" {
            let dir = self.cfg.tls_dir.as_ref()?;
            return Some(match std::fs::read(dir.join("ca.crt")) {
                Ok(b) => Resp::new(200, b, "application/x-x509-ca-cert").with(
                    "Content-Disposition",
                    "attachment; filename=\"cortex-hub-ca.crt\"",
                ),
                Err(e) => Resp::text(500, &e.to_string()),
            });
        }
        if VIEWS.contains(&path) || path.starts_with("/panel/") {
            let page = PAGE
                .replace("__CSRF__", &self.csrf)
                .replace("__CREDIT__", &CREDIT.replace("\r\n", "\n"));
            return Some(Resp::html(200, page));
        }
        match path {
            "/api/review" => return Some(self.review_get(r)),
            "/api/memories" => {
                if !self.is_owner(r) {
                    return Some(Resp::text(403, "the hub's owner only"));
                }
                let base = std::env::var("CORTEX_MEMORY_ROOT")
                    .unwrap_or_else(|_| "/claude-projects".into());
                return Some(Resp::json(
                    200,
                    &json!({"folders": memory_folders(Path::new(&base))}),
                ));
            }
            "/api/vaults" => return Some(self.vaults_get(r)),
            "/api/bridges" => return Some(self.bridges_get(r)),
            _ => {}
        }
        if let Some(rest) = path.strip_prefix("/v/") {
            if !rest.is_empty() && !rest.contains('/') {
                return Some(Resp::redirect(&format!("{path}/")));
            }
            let (raw, rel) = rest.split_once('/')?;
            if raw.is_empty() {
                return None;
            }
            let name = unquote(raw);
            let rel = if rel.is_empty() { "Panel.html" } else { rel };
            let v = shown.get(&name).or_else(|| {
                shown
                    .iter()
                    .find(|(n, _)| subdomain(n) == name)
                    .map(|x| x.1)
            })?;
            if COMBINED.contains(&rel) {
                return Some(self.combined(r, v, rel));
            }
            return self.served(v, rel);
        }
        None
    }

    fn review_get(&self, r: &Req) -> Resp {
        let mine: Vec<(String, PathBuf)> = self
            .vaults()
            .into_iter()
            .filter(|(n, _)| self.may(r, "review", n))
            .collect();
        if mine.is_empty() {
            return Resp::text(403, "you review no cortex");
        }
        let name = first(&parse_qs(r.query()), "vault");
        let dir = self.review_dir();
        if name.is_empty() {
            let mut out = Vec::new();
            for (n, _) in &mine {
                let items: Vec<Value> = read_store(&dir.join(format!("{n}.jsonl")))
                    .into_iter()
                    .map(|x| x.1)
                    .collect();
                if items.is_empty() {
                    continue;
                }
                let open: Vec<&Value> =
                    items.iter().filter(|i| !truthy(i.get("decided"))).collect();
                let mut actions = Map::new();
                for a in ["consolidate", "fix", "obsolete", "merge"] {
                    actions.insert(
                        a.into(),
                        json!(open
                            .iter()
                            .filter(|i| i.get("action").and_then(Value::as_str) == Some(a))
                            .count()),
                    );
                }
                out.push(json!({"name": n, "total": items.len(), "open": open.len(),
                    "actions": Value::Object(actions)}));
            }
            let progress = read_json(&dir.join("progress.json")).unwrap_or(json!({}));
            return Resp::json(200, &json!({"vaults": out, "progress": progress}));
        }
        if !mine.iter().any(|(n, _)| *n == name) {
            return Resp::text(404, "no such cortex");
        }
        let items: Vec<Value> = read_store(&dir.join(format!("{name}.jsonl")))
            .into_iter()
            .map(|x| x.1)
            .collect();
        Resp::json_utf8(200, &json!({"vault": name, "items": items}))
    }

    fn vaults_get(&self, r: &Req) -> Resp {
        let scopes = self.scopes();
        let shown = self.shown(r);
        let owner = self.is_owner(r);
        let w = self.who(r);
        let mut data: Vec<Map<String, Value>> = shown.iter().map(|(n, v)| summary(n, v)).collect();
        for d in &mut data {
            let name = d["name"].as_str().unwrap_or("").to_string();
            let scope = scopes
                .get(&name)
                .and_then(Value::as_str)
                .unwrap_or("local")
                .to_string();
            d.insert("scope".into(), json!(scope));
            let sub = subdomain(&name);
            if let Some(dom) = self.cfg.domain.as_deref().filter(|x| x.contains('.')) {
                d.insert(
                    "url".into(),
                    json!(format!("{}/", self.url(&format!("{sub}.{dom}"), false))),
                );
            }
            if scope == "lan" && self.cfg.lan_domain.is_some() {
                if let Some(u) = self.vault_url(&name, "lan") {
                    d.insert("lan_url".into(), json!(u));
                }
            }
            if let Some(ip) = &self.cfg.lan_ip {
                if scope == "lan" {
                    d.insert(
                        "ip_url".into(),
                        json!(format!("{}/v/{sub}/", self.url(ip, true))),
                    );
                }
            }
            if self.cfg.lan && self.cfg.lan_names.contains(&r.hostname()) {
                // behind a reverse proxy only its own name resolves: every panel by path on it (no by-IP link)
                let u = format!("https://{}/v/{sub}/", r.hostname());
                d.insert("url".into(), json!(u));
                d.insert("lan_url".into(), json!(u));
                d.remove("ip_url");
            }
        }
        for d in &mut data {
            let name = d["name"].as_str().unwrap_or("").to_string();
            let can: Vec<&str> = users::RIGHTS
                .iter()
                .map(|(right, _)| *right)
                .filter(|right| users::allows(w.as_ref(), right, Some(&name)))
                .collect();
            d.insert("can".into(), json!(can));
        }
        let review = owner
            || data.iter().any(|d| {
                d["can"]
                    .as_array()
                    .is_some_and(|c| c.iter().any(|x| x == "review"))
            });
        let user = match &w {
            Some(w) if self.cfg.lan => json!({"name": w.name, "admin": w.admin,
                "account": w.id != "owner" && w.id != users::KEY_ID}),
            _ => Value::Null,
        };
        let hub = json!({
            "scope": if self.cfg.lan { "lan" } else { "localhost" },
            "tls": self.cfg.tls,
            "login": self.cfg.key.is_some(),
            "domain": self.cfg.domain,
            "owner": owner,
            "lan": if owner && !self.cfg.lan { json!(self.cfg.lan_domain) } else { Value::Null },
            "connect": owner && self.cfg.engine.as_ref().is_some_and(|e| e.join("template-vault").is_dir()),
            "mcp": owner && self.mcp.is_some(),
            "combine": owner && self.mcp.as_ref().is_some_and(|m| m.bridges.is_some()),
            "review": review,
            "forum": owner && self.forum.is_some(),
            "people": owner && self.cfg.data.is_some() && self.people_base(r).is_some(),
            "user": user,
        });
        let t = iso_seconds(chrono::Local::now().naive_local());
        Resp::json(
            200,
            &json!({"vaults": data.into_iter().map(Value::Object).collect::<Vec<_>>(), "hub": hub, "t": t}),
        )
    }

    fn bridges_store(&self) -> Option<&std::sync::Arc<cortex_mcp::bridges::Store>> {
        self.mcp.as_ref().and_then(|m| m.bridges.as_ref())
    }

    /// `GET /api/bridges`: the combinations, for a hub admin.
    fn bridges_get(&self, r: &Req) -> Resp {
        if !self.is_owner(r) {
            return Resp::text(403, "only a hub admin combines cortexes");
        }
        let store = self.bridges_store();
        Resp::json_utf8(
            200,
            &json!({"groups": store.map_or(Vec::new(), |s| s.list()),
                "vaults": self.shown(r).keys().collect::<Vec<_>>(),
                "available": store.is_some()}),
        )
    }

    /// `POST /api/bridges/<create|enabled|mode|delete|split-preview|split>`: a hub admin's, in a browser.
    pub(super) fn bridges_post(&self, r: &Req, path: &str) -> Resp {
        if !self.is_owner(r) {
            return Resp::text(403, "only a hub admin combines cortexes");
        }
        if !r.csrf_ok(self) {
            return Resp::text(403, "stale page: reload it");
        }
        let action = path.rsplit('/').next().unwrap_or("");
        let err = |code: u16, m: &str| Resp::json(code, &json!({"error": m}));
        let Some(store) = self.bridges_store() else {
            return err(404, "this hub serves no MCP, so it has no combinations");
        };
        let req = match json_object(r.body) {
            Ok(o) => o,
            Err(e) => return err(400, &e),
        };
        let _one_at_a_time = self.creating.lock().unwrap_or_else(|e| e.into_inner());
        let gid = req.get("id").and_then(Value::as_str);
        let none = Value::Null;
        let out: Result<Value, String> = match (action, gid) {
            ("create", _) => {
                let known: std::collections::BTreeSet<String> = self.shown(r).into_keys().collect();
                let mode = if py_truthy(req.get("mode")) {
                    req.get("mode").cloned().unwrap_or(Value::Null)
                } else {
                    json!("read")
                };
                store.create(req.get("vaults"), &mode, req.get("name"), Some(&known))
            }
            ("split-preview" | "split" | "enabled" | "mode" | "delete", Some(id)) => {
                if store.get(id).is_none() {
                    return err(404, "no such combination");
                }
                match action {
                    "split-preview" => bridge_views::settlement(store, id, &self.shown(r), None)
                        .ok_or_else(|| "no such combination".to_string()),
                    "split" => bridge_views::apply_split(
                        store,
                        id,
                        &self.shown(r),
                        req.get("items"),
                        &|vault: &Path, paths: &[String], message: &str| {
                            let paths: Vec<&str> = paths.iter().map(String::as_str).collect();
                            cortex_mcp::gitcommit::commit_paths(vault, &paths, message)
                        },
                        None,
                    )
                    .and_then(|o| o.ok_or_else(|| "no such combination".to_string())),
                    "delete" => store.delete(id).map(|_| json!({"deleted": id})),
                    "enabled" => store
                        .set_enabled(id, req.get("enabled").unwrap_or(&none))
                        .map(|v| v.unwrap_or(Value::Null)),
                    _ => store
                        .set_mode(id, req.get("mode").unwrap_or(&none))
                        .map(|v| v.unwrap_or(Value::Null)),
                }
            }
            _ => Err(
                "create, enabled, mode, delete, split-preview or split, with the combination's id"
                    .into(),
            ),
        };
        match out {
            Ok(v) => {
                for name in store.sync(&self.cfg.root) {
                    cortex_mcp::gitcommit::commit_paths(
                        &self.cfg.root.join(&name),
                        &["_brain/config.json"],
                        "combinations: siblings follow the hub's groups",
                    );
                }
                Resp::json_utf8(200, &v)
            }
            Err(e) => err(400, &e),
        }
    }
}
