import sys, json, tempfile, shutil, io, contextlib
from pathlib import Path
S = Path(r"C:/Users/AdhonysDiaz/Dev/cortex/cortex-engine-learn/template-vault/_brain/scripts")
sys.path.insert(0, str(S)); sys.path.insert(0, str(S/"tests"))
import brain, test_brain as T
tmp = Path(tempfile.mkdtemp()); v = tmp/"V"; T.make_vault(v, "V")
def run(*a):
    o, e = io.StringIO(), io.StringIO()
    with contextlib.redirect_stdout(o), contextlib.redirect_stderr(e):
        try: c = brain.main(["--vault", str(v), *a])
        except SystemExit as x: c = f'SystemExit({x.code})'
    return c, (o.getvalue()+e.getvalue()).strip()
run("new","--layer","1","--title","Orders","--summary","Daily order cycle: intake, cutoff and dispatch.")
run("new","--layer","2","--up","Orders","--title","Order cutoff is at 2pm EST","--summary","The daily cutoff decides which orders enter the dispatch wave.")
base = dict(up="Order cutoff is at 2pm EST", title="Cutoff moved to 3pm on Fridays", summary="Friday orders close one hour later.",
            content="On Fridays the cutoff is 3pm.", evidence="Seen in the Friday wave config.", truth="historical")
def case(name, **kw):
    d = {**base, **kw}; args = ["learn"]
    for k, val in d.items():
        if val is None: continue
        args += ["--"+k.replace("_","-"), *(val if isinstance(val, list) else [val])]
    c, m = run(*args); print(f"{name:28} exit={c} | {m[:170].replace(chr(10),' / ')}")
case("ok historical")
case("no content", title="No content case", content="")
case("no evidence", title="No evidence case", evidence="")
case("summary 200 chars", title="Long summary case", summary="x "*100)
case("spanish summary", title="Spanish summary case", summary="El corte de pedidos cambia los viernes por la tarde.")
case("current no contract", title="Current no contract", truth="current")
case("link in content", title="Link in content", content="See [[Orders]] now.")
case("unknown up", title="Unknown parent case", up="Nope")
case("bad type", title="Bad type case", type="note")
case("bad title chars", title="Bad: title/case?")
case("secret", title="Secret case here", content="password=hunter2hunter2 token abcdefghijklmnop1234")
case("too many words", title="Too many words case", content="word "*400)
case("dup close", title="Cutoff moved to 3pm on Fridays again", summary="Friday orders close one hour later.")
case("multi fault", title="Multi fault case", summary="El corte cambia por la tarde.", content="", truth="current")
shutil.rmtree(tmp, ignore_errors=True)
