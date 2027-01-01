"""Drives the real app through WebKitWebDriver: painting, velocity, undo, playback, patterns, crash recovery.

Usage: python3 -I app/e2e/smoke.py [steps.png] [roll.png] [synth.png] [song.png] [audio.png] [effects.png] [recover.png] [versions.png] [palette.png] [shared.png] [record.png] [takes.png] [hear.png] [sound.png] [drop.png] [layer.png] [layers.png] [instrument.png] [library.png] [shelf.png] [kit.png] [eq.png] [punch.png] [part.png] [font.png] [guide.png] [plugins.png] [yours.png] [pads.png] [chop.png] [external.png] [knob.png] [moves.png] [devices.png] [edit.png] [feel.png] [export.png] [walk.png]
(build the app first, the cli package for its demo project, and the example test_plugin of the plugins package; plays silently)
"""
import threading
import base64, json, math, os, re, signal, struct, subprocess, shutil, sys, tempfile, time, urllib.request, wave, zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
PORT = 4455
# Set HEADNOD_BIN to test a packaged copy.
BINARY = os.environ.get("HEADNOD_BIN", str(ROOT / "target/release/headnod"))
# Set HEADNOD_SIZE, such as 954x1152, for a window of that size where nothing else decides it. Running on a
# screen of its own keeps the user's mouse out of the test and the test out of the user's way:
# dbus-run-session -- mutter --headless --wayland --virtual-monitor 1920x1200 --wayland-display=test
# It prints which DISPLAY it uses, which the windows of plugins need.
SIZE = os.environ.get("HEADNOD_SIZE")
data = tempfile.mkdtemp(prefix="smoke-data-")
# All sound goes to a temporary virtual device, which the recording test also listens to. Neither the
# speakers nor the microphone are used.
sink = f"smoke{os.getpid()}"
module = subprocess.run(["pactl", "load-module", "module-null-sink", f"sink_name={sink}"], capture_output=True, text=True, check=True).stdout.strip()
# A microphone that only hears what this test plays into it.
voice = f"voice{os.getpid()}"
extra = []
voice_module = subprocess.run(["pactl", "load-module", "module-null-sink", "media.class=Audio/Source/Virtual", f"sink_name={voice}", "channel_map=front-left,front-right"], capture_output=True, text=True, check=True).stdout.strip()
# The app's own settings send its sound there. This has to be written before it starts.
Path(data, "sound.json").write_text(json.dumps({"output": f"pipewire:{sink}", "buffer": 256}))
players = []
# The only plugins that the app can see, one of them broken.
clap = Path(data, "clap")
clap.mkdir()
shutil.copy(ROOT / "target/release/examples/libtest_plugin.so", clap / "Test.clap")
vst = Path(data, "vst3")
inside = vst / f"Other.vst3/Contents/{os.uname().machine}-linux"
inside.mkdir(parents=True)
shutil.copy(ROOT / "target/release/examples/libtest_vst.so", inside / "Other.so")
(clap / "Broken.clap").write_text("not a plugin")
driver = subprocess.Popen(["WebKitWebDriver", f"--port={PORT}"], env={**os.environ, "HEADNOD_DATA": data, "CLAP_PATH": str(clap), "VST3_PATH": str(vst), "TAURI_AUTOMATION": "true", "TAURI_WEBVIEW_AUTOMATION": "true"})
session = None
folder = None


def call(method, path, body=None):
    data = None if body is None else json.dumps(body).encode()
    r = urllib.request.Request(f"http://127.0.0.1:{PORT}{path}", data, {"Content-Type": "application/json"}, method=method)
    try:
        return json.load(urllib.request.urlopen(r, timeout=20))["value"]
    except urllib.error.HTTPError as e:
        raise RuntimeError(e.read().decode()) from None


def start(*args):
    global session
    session = call("POST", "/session", {"capabilities": {"alwaysMatch": {"webkitgtk:browserOptions": {"binary": BINARY, "args": list(args)}}}})["sessionId"]
    time.sleep(2)
    if SIZE:
        call("POST", f"/session/{session}/window/rect", dict(zip(("width", "height"), map(int, SIZE.split("x")))))
        time.sleep(0.5)
        # A window that starts out wide opens the sound browser, which a narrow one leaves closed.
        if not start.sized:
            js("if (document.querySelector('.browser')) [...document.querySelectorAll('.status button')].find((b)=>b.textContent.includes('Sounds')).click()")
            time.sleep(0.3)
        start.sized = True
        print("window", js("return [innerWidth,innerHeight,!!document.querySelector('.browser')]"), flush=True)
    got = invoke("view")
    if got["sound"]["output"] != f"pipewire:{sink}" or got["audioError"]:
        raise RuntimeError(f"the app is not using the test's output: {got['sound']} {got['audioError']}")


start.sized = False


def crash():
    """Kills the app this test started, giving it no chance to tidy up."""
    global session
    # A packaged copy may be started by other programs.
    below = [str(driver.pid)]
    for pid in below:
        below += subprocess.run(["pgrep", "-P", pid], capture_output=True, text=True).stdout.split()
    for pid in below:
        if Path(f"/proc/{pid}/comm").read_text().strip() == "headnod":
            os.kill(int(pid), signal.SIGKILL)
            break
    else:
        raise RuntimeError("the app was not found")
    time.sleep(0.5)
    try:
        call("DELETE", f"/session/{session}")
    except Exception:
        pass
    session = None
    time.sleep(1)


def js(script, *args):
    return call("POST", f"/session/{session}/execute/sync", {"script": script, "args": list(args)})


def invoke(name, args=None):
    return call("POST", f"/session/{session}/execute/async", {
        "script": "const d=arguments[2];window.__TAURI_INTERNALS__.invoke(arguments[0],arguments[1]).then(d,e=>d({error:String(e)}))",
        "args": [name, args or {}]})


def click(label):
    js("[...document.querySelectorAll('button')].find(b=>b.textContent.includes(arguments[0])||(b.ariaLabel??'').includes(arguments[0])).click()", label)
    time.sleep(0.3)


def drag(points):
    """Presses at the first (step, row) pad, passes through the rest, releases. Offsets are in pixels."""
    box = js("const c=document.querySelector('.grid canvas'),r=c.getBoundingClientRect();return [r.x,r.y,Number(c.dataset.pad)]")
    at = lambda p: {"type": "pointerMove", "duration": 40, "x": int(box[0] + p[0] * box[2] + p[0] // 4 * 10 + box[2] / 2), "y": int(box[1] + p[1] * 42 + 21 + (p[2] if len(p) > 2 else 0))}
    moves = [at(points[0]), {"type": "pointerDown", "button": 0}, *map(at, points[1:]), {"type": "pointerUp", "button": 0}]
    call("POST", f"/session/{session}/actions", {"actions": [{"type": "pointer", "id": "mouse", "parameters": {"pointerType": "mouse"}, "actions": moves}]})
    time.sleep(0.3)


def roll(points):
    """Drags through (tick, pitch) points in the piano roll. A pitch of None means the velocity lane."""
    r = js("const v=document.querySelector('.rollView'),r=v.getBoundingClientRect();return [r.x,r.y,v.scrollLeft,v.scrollTop,Number(v.dataset.zoom),v.clientHeight]")
    def at(p):
        y = r[5] - p[2] if p[1] is None else (127 - p[1]) * 16 + 8 - r[3]
        return {"type": "pointerMove", "duration": 40, "x": round(r[0] + 58 + p[0] * r[4] - r[2]), "y": round(r[1] + y)}
    moves = [at(points[0]), {"type": "pointerDown", "button": 0}, *map(at, points[1:]), {"type": "pointerUp", "button": 0}]
    call("POST", f"/session/{session}/actions", {"actions": [{"type": "pointer", "id": "mouse", "parameters": {"pointerType": "mouse"}, "actions": moves}]})
    time.sleep(0.3)


def press(key):
    call("POST", f"/session/{session}/actions", {"actions": [{"type": "key", "id": "keys", "actions": [{"type": "keyDown", "value": key}, {"type": "keyUp", "value": key}]}]})
    time.sleep(0.3)


def choose(label, value):
    js("""const s=[...document.querySelectorAll('.tools label')].find(l=>l.firstChild.textContent===arguments[0]).querySelector('select');
       s.value=arguments[1];s.dispatchEvent(new Event('change',{bubbles:true}))""", label, value)
    time.sleep(0.2)


def melody(row):
    v = invoke("view")
    p = next(p for p in v["project"]["patterns"] if p["id"] == v["pattern"])
    return [[n["start"], n["pitch"], n["length"]] for n in p["notes"].get(str(v["project"]["channels"][row]["id"]), [])]


def shift(down):
    call("POST", f"/session/{session}/actions", {"actions": [{"type": "key", "id": "keys", "actions": [{"type": "keyDown" if down else "keyUp", "value": "\ue008"}]}]})


def notes(row):
    v = invoke("view")
    p = next(p for p in v["project"]["patterns"] if p["id"] == v["pattern"])
    return {n["start"] // 240: round(n["velocity"], 2) for n in p["notes"].get(str(v["project"]["channels"][row]["id"]), [])}


def check(what, got, want):
    print("ok  " if got == want else "FAIL", what, "" if got == want else f"got {got}, wanted {want}")
    check.failed |= got != want


check.failed = False
try:
    time.sleep(1)
    start()
    invoke("edit", {"command": {"type": "setMasterGain", "gain": 0}, "gesture": False})

    # The walkthrough, by doing what it says. Saving and exporting open windows of the system, so they are skipped.
    step = lambda: js("return document.querySelector('.walk li.now h3')?.lastChild.textContent")
    outlined = lambda: js("""const s=document.adoptedStyleSheets.flatMap((x)=>[...x.cssRules]).map((r)=>r.selectorText);
        return s.length?[...document.querySelectorAll(s[0])].map((e)=>e.ariaLabel??e.textContent):[]""")
    check("newcomers are invited", js("return !!document.querySelector('.invitation')"), True)
    empty = invoke("view")["project"]
    click("Make a beat step by step")
    check("to the walkthrough, once", js("return [!!document.querySelector('.walk'),!!document.querySelector('.invitation')]"), [True, False])
    js("[...document.querySelectorAll('.walk button')].find((b)=>b.textContent==='Start').click()")
    time.sleep(0.3)
    check("it starts with the kick", step(), "Put down the kick")
    for s in (0, 7, 10):
        drag([(s, 0)])
    check("doing a step goes on to the next", step(), "Add the snare")
    for s in (4, 12):
        drag([(s, 1)])
    check("what to press is outlined", [step(), outlined()], ["Listen to it", ["Play"]])
    if len(sys.argv) > 38:
        Path(sys.argv[38]).write_bytes(base64.b64decode(call("GET", f"/session/{session}/screenshot")))
    click("Play")
    time.sleep(0.4)
    check("playing counts as well", step(), "Lay hi-hats over the top")
    click("Stop")
    for s in range(0, 16, 2):
        drag([(s, 3)])
    check("the next one wants another tool", [step(), outlined()], ["Make some hits softer", ["Volume"]])
    if len(sys.argv) > 38:
        Path(sys.argv[38]).with_suffix(".2.png").write_bytes(base64.b64decode(call("GET", f"/session/{session}/screenshot")))
    click("Volume")
    for s in (2, 6, 10, 14):
        drag([(s, 3), (s, 3, 20), (s, 3, 40)])
    check("softer hits are noticed", [step(), outlined()], ["Give it swing", ["Swing"]])
    check("and clicking adds steps again", js("return document.querySelector('.stepTools .choice .on').textContent"), "Steps")
    js("document.querySelector('.deck .knob[aria-label=Swing]').focus()")
    for _ in range(40):
        if step() != "Give it swing":
            break
        press("\ue013")
    check("so is swing", [step(), outlined()], ["Play a bassline", ["Edit Bass notes"]])
    js("document.querySelector('.sequencer [aria-label=\"Edit Bass notes\"]').click()")
    time.sleep(0.5)
    for t in (30, 1700, 2450):
        roll([(t, 60)])
    check("and a bassline", [step(), outlined()], ["Turn it into a song", ["Song"]])
    js("document.querySelector('.tabs button:nth-child(3)').click()")
    time.sleep(0.4)
    invoke("edit", {"command": {"type": "addClip", "lane": 0, "pattern": 1, "start": 0, "length": 4 * 3840}, "gesture": False})
    js("window.__TAURI_INTERNALS__.invoke('plugin:event|emit',{event:'changed',payload:null})")
    time.sleep(0.5)
    check("and a song", [step(), outlined()], ["Save it", ["Project menu"]])
    click("Skip this step")
    click("Skip this step")
    check("steps can be skipped", js("return [document.querySelectorAll('.walk li.done').length,document.querySelector('.walk [role=status]').textContent]"), [10, "That is a whole song, from nothing. Well done."])
    click("Start over")
    check("it can start over", js("return [localStorage.getItem('walk'),document.adoptedStyleSheets.flatMap((s)=>[...s.cssRules]).length]"), [None, 0])
    js("document.querySelector('.guide header button').click()")
    js("document.querySelector('.tabs button').click()")
    time.sleep(0.3)
    for _ in range(80):
        if not invoke("view")["canUndo"]:
            break
        click("Undo")
    check("undo goes all the way back to an empty beat", [notes(r) for r in (0, 1, 3, 7)], [{}] * 4)
    invoke("edit", {"command": {"type": "setMasterGain", "gain": 0}, "gesture": False})
    check("with nothing left over", invoke("view")["project"] == empty, True)

    drag([(0, 0)])
    check("clicking a pad adds a step", notes(0), {0: 0.8})
    drag([(4, 1), (7, 1)])
    check("dragging paints steps", notes(1), {4: 0.8, 5: 0.8, 6: 0.8, 7: 0.8})
    click("Undo")
    check("one undo removes the whole drag", notes(1), {})
    click("Redo")
    check("redo restores it", len(notes(1)), 4)
    # WebKitWebDriver never releases the right button, so this uses the Shift equivalent.
    shift(True)
    drag([(0, 0), (0, 0, 20), (0, 0, 40)])
    shift(False)
    check("Shift-drag down lowers velocity", notes(0), {0: 0.4})
    drag([(0, 0)])
    check("clicking a lit pad clears it", notes(0), {})

    # How to export. Saving is not tried, because that opens a window of the system.
    js("document.querySelector('.menu button[aria-haspopup=menu]').click()")
    time.sleep(0.3)
    click("Export song…")
    formats = lambda: js("return [...document.querySelectorAll('.export input[type=radio]')].map((r)=>r.parentElement.querySelector('b').textContent)")
    check("a song can be WAV, FLAC or MP3", formats(), ["WAV", "FLAC", "MP3"])
    js("const s=document.querySelector('.export select');s.value='-14';s.dispatchEvent(new Event('change',{bubbles:true}))")
    time.sleep(0.3)
    check("matching its loudness offers to soften peaks", js("return document.querySelector('.export input[type=checkbox]')?.checked"), True)
    check("a WAV has no title", js("return document.querySelectorAll('.export .text input').length"), 0)
    js("document.querySelectorAll('.export input[type=radio]')[2].click()")
    time.sleep(0.2)
    texts = lambda: js("return [...document.querySelectorAll('.export .text input')].map((i)=>i.value)")
    check("an MP3 can have a title and an artist", texts(), ["", ""])
    js("document.querySelectorAll('.export .text input')[1].focus()")
    for key in "Nas x":
        press(key)
    check("typing them does not play or switch anything", [texts(), invoke("transport")["playing"]], [["", "Nas x"], False])
    if len(sys.argv) > 37:
        Path(sys.argv[37]).write_bytes(base64.b64decode(call("GET", f"/session/{session}/screenshot")))
    click("Cancel")
    js("document.querySelector('.menu button[aria-haspopup=menu]').click()")
    time.sleep(0.3)
    click("Export each track…")
    check("tracks cannot be MP3, and keep their loudness", [formats(), js("return !!document.querySelector('.export select')")], [["WAV", "FLAC"], False])
    click("Cancel")

    # How single hits are played. Row 1 has steps 4 to 7.
    plain = invoke("view")["project"]
    snare = plain["channels"][1]["id"]
    played = lambda: [(n["start"] // 240, n.get("nudge", 0), n.get("roll", 1)) for n in invoke("view")["project"]["patterns"][0]["notes"][str(snare)]]
    tool = lambda name: (js("[...document.querySelectorAll('.stepTools .choice button')].find((b)=>b.textContent===arguments[0]).click()", name), time.sleep(0.2))
    across = lambda step, by: call("POST", f"/session/{session}/actions", {"actions": [{"type": "pointer", "id": "mouse", "parameters": {"pointerType": "mouse"}, "actions": [
        {"type": "pointerMove", "duration": 40, "x": by_[0], "y": by_[1]} if by_ else {"type": "pointerDown", "button": 0} for by_ in [js("const c=document.querySelector('.grid canvas'),r=c.getBoundingClientRect(),p=Number(c.dataset.pad);return [Math.round(r.x+arguments[0]*p+Math.floor(arguments[0]/4)*10+p/2),Math.round(r.y+63)]", step), None, js("const c=document.querySelector('.grid canvas'),r=c.getBoundingClientRect(),p=Number(c.dataset.pad);return [Math.round(r.x+arguments[0]*p+Math.floor(arguments[0]/4)*10+p/2+p*arguments[1]),Math.round(r.y+63)]", step, by)]] + [{"type": "pointerUp", "button": 0}]}]})
    tool("Timing")
    across(5, 0.25)
    across(6, -3)
    time.sleep(0.3)
    check("dragging a hit sideways plays it late or early, but no more than half a step", [(s, abs(n - w) <= 6) for (s, n, _), w in zip(played(), [0, 60, -120, 0])], [(4, True), (5, True), (6, True), (7, True)])
    drag([(0, 1)])
    check("it does not add steps", len(played()), 4)
    if len(sys.argv) > 36:
        Path(sys.argv[36]).with_suffix(".2.png").write_bytes(base64.b64decode(call("GET", f"/session/{session}/screenshot")))
    tool("Rolls")
    drag([(7, 1)])
    drag([(7, 1)])
    check("clicking a hit divides it", played()[3], (7, 0, 3))
    js("[...document.querySelectorAll('.name .sound')][1].click()")
    time.sleep(0.3)
    js("document.querySelector('.stepTools [role=slider]').focus()")
    for _ in range(4):
        press("\ue013")
    check("a row can swing on its own", [invoke("view")["project"]["channels"][1].get("swing", 0) > 0, invoke("view")["project"]["swing"]], [True, 0])
    if len(sys.argv) > 36:
        Path(sys.argv[36]).write_bytes(base64.b64decode(call("GET", f"/session/{session}/screenshot")))
    click("Follow the song")
    check("or follow the song again", "swing" in invoke("view")["project"]["channels"][1], False)
    tool("Volume")
    drag([(4, 1), (4, 1, 20), (4, 1, 40)])
    check("dragging down with Volume makes a hit quieter", notes(1)[4], 0.4)
    tool("Steps")
    for _ in range(12):
        if invoke("view")["project"] == plain:
            break
        click("Undo")
    check("undo takes all of it back", invoke("view")["project"] == plain, True)

    click("Play")
    time.sleep(1)
    t = invoke("transport")
    check("playback runs", t["playing"] and t["position"] > 500, True)
    check("the playhead is visible", js("return document.querySelector('.playhead').style.opacity"), "1")
    click("Stop")
    time.sleep(0.2)
    t = invoke("transport")
    check("stop returns to the start", [t["playing"], t["position"]], [False, 0])
    check("no dropouts", t["dropouts"], 0)

    KEYS_ROW = 8
    js("document.querySelector('[aria-label=\"Edit Keys notes\"]').click()")
    time.sleep(0.4)
    roll([(250, 60)])
    check("clicking the roll draws a snapped note", melody(KEYS_ROW), [[240, 60, 240]])
    roll([(300, 60), (300 + 480, 63)])
    check("dragging moves it in time and pitch", melody(KEYS_ROW), [[720, 63, 240]])
    roll([(720 + 230, 63), (720 + 230 + 480, 63)])
    check("dragging the edge resizes it", melody(KEYS_ROW), [[720, 63, 720]])
    roll([(730, None, 60), (730, None, 33)])
    check("the velocity lane sets velocity", [round(v, 1) for v in notes(KEYS_ROW).values()], [0.5])
    press("\ue013")
    check("arrow up raises the pitch", melody(KEYS_ROW), [[720, 64, 720]])
    press("\ue017")
    check("Delete removes the selection", melody(KEYS_ROW), [])
    click("Undo")
    check("undo brings it back", melody(KEYS_ROW), [[720, 64, 720]])
    choose("Draw", "Minor 7")
    roll([(1930, 60)])
    check("a chord is stamped with the last length", melody(KEYS_ROW)[1:], [[1920, p, 720] for p in (60, 63, 67, 70)])
    if len(sys.argv) > 2:
        Path(sys.argv[2]).write_bytes(base64.b64decode(call("GET", f"/session/{session}/screenshot")))
    click("Beat")

    click("Synth")
    synth = lambda: invoke("view")["project"]["channels"][-1]["synth"]
    check("adding a synth opens its controls", js("return document.querySelectorAll('.synth').length"), 1)
    js("""const s=document.querySelector('.synth select');s.value='Pluck';s.dispatchEvent(new Event('change',{bubbles:true}))""")
    time.sleep(0.3)
    check("choosing a preset applies it", [synth()["wave"], synth()["sustain"]], ["saw", 0])
    turn = lambda x: call("POST", f"/session/{session}/actions", {"actions": [{"type": "pointer", "id": "mouse", "parameters": {"pointerType": "mouse"}, "actions": x}]})
    x, y = js("const r=document.querySelector('[role=slider][aria-label=Cutoff]').getBoundingClientRect();return [Math.round(r.x+r.width/2),Math.round(r.y+15)]")
    turn([{"type": "pointerMove", "duration": 40, "x": x, "y": y}, {"type": "pointerDown", "button": 0},
          {"type": "pointerMove", "duration": 80, "x": x, "y": max(2, y - 200)}, {"type": "pointerUp", "button": 0}])
    time.sleep(0.3)
    check("dragging a knob up reaches its maximum", synth()["cutoff"], 18000)
    roll([(10, 60)])
    check("the synth has notes in the roll", len(melody(-1)), 1)
    click("▾")
    check("the synth panel folds away", js("return document.querySelectorAll('.synth [role=slider]').length"), 0)
    click("Undo")
    click("Play with keyboard")
    click("Rec")
    time.sleep(0.5)
    hold = lambda key, down: call("POST", f"/session/{session}/actions", {"actions": [{"type": "key", "id": "keys", "actions": [{"type": "keyDown" if down else "keyUp", "value": key}]}]})
    for key in "zc":
        hold(key, True)
        time.sleep(0.3)
        hold(key, False)
    time.sleep(0.3)
    check("typing records notes into the pattern", sorted(n[1] for n in melody(-1)), [48, 52])
    check("recorded notes sit on steps", [n[0] % 240 for n in melody(-1)], [0, 0])
    click("Stop")
    check("stopping ends the recording", invoke("view")["recording"], False)
    click("Undo")
    check("one undo removes the whole take", melody(-1), [])
    click("Play with keyboard")
    if len(sys.argv) > 3:
        Path(sys.argv[3]).write_bytes(base64.b64decode(call("GET", f"/session/{session}/screenshot")))
    click("Beat")

    # Drum pads.
    click("Pads")
    rows = [c for c in invoke("view")["project"]["channels"] if not c["timeline"]]
    check("every row has a pad, from the bottom left", js("return [12,8].map((i)=>document.querySelectorAll('.pad')[i].textContent.slice(1))"), [rows[0]["name"], rows[4]["name"]])
    def recorded(play):
        """The rows and velocities that this adds to the pattern. Takes them back afterwards."""
        old = invoke("view")["project"]["patterns"][0]["notes"]
        click("Rec")
        time.sleep(0.3)
        play()
        time.sleep(0.5)
        new = invoke("view")["project"]["patterns"][0]["notes"]
        click("Stop")
        click("Undo")
        check("one undo takes the hits back", invoke("view")["project"]["patterns"][0]["notes"], old)
        return sorted({(next(i for i, c in enumerate(rows) if str(c["id"]) == k), round(n["velocity"], 2)) for k, all_ in new.items() for n in all_ if n not in old.get(k, [])})
    def keys():
        for key in "zs":
            hold(key, True)
            time.sleep(0.1)
            hold(key, False)
    check("the computer keyboard plays the pads", recorded(keys), [(0, 0.8), (5, 0.8)])
    def mouse_hit():
        x, y = js("const r=document.querySelector('[data-pad=\"1\"]').getBoundingClientRect();return [r.x+r.width/2,r.y+2]")
        call("POST", f"/session/{session}/actions", {"actions": [{"type": "pointer", "id": "mouse", "parameters": {"pointerType": "mouse"}, "actions": [{"type": "pointerMove", "x": round(x), "y": round(y)}, {"type": "pointerDown", "button": 0}, {"type": "pause", "duration": 80}, {"type": "pointerUp", "button": 0}]}]})
    check("a hit near the top is loud", [(row, v > 0.95) for row, v in recorded(mouse_hit)], [(1, True)])
    controller = subprocess.Popen([ROOT / "target/release/examples/virtual_pads"], stdin=subprocess.PIPE, text=True)
    def send(*notes, down=0.03):
        for channel, note, velocity in notes:
            for v in (velocity, 0):
                controller.stdin.write(f"{channel} {note} {v}\n")
                controller.stdin.flush()
                time.sleep(down)
    try:
        for _ in range(50):
            if any("Test pads" in k for k in invoke("view")["keyboards"]):
                break
            time.sleep(0.1)
        check("a controller's usual notes hit the pads", recorded(lambda: send((9, 36, 127), (9, 38, 64))), [(0, 1.0), (2, 0.5)])
        click("Set up a controller")
        check("setting it up asks for the first pad", js("return [document.querySelector('.pads [role=status]').textContent.slice(0,9),document.querySelector('.wanted').dataset.pad]"), ["Hit pad 1", "0"])
        send((9, 50, 100), (9, 41, 100), (9, 41, 100), (9, 60, 100), down=0.15)
        check("each new pad is counted once", [invoke("view")["pads"], js("return document.querySelector('.wanted').dataset.pad")], [{"known": 0, "learning": 3}, "3"])
        if len(sys.argv) > 29:
            Path(sys.argv[29]).write_bytes(base64.b64decode(call("GET", f"/session/{session}/screenshot")))
        click("Done")
        check("then its own notes hit them", recorded(lambda: send((9, 41, 127), (9, 60, 64))), [(1, 1.0), (2, 0.5)])
        check("the set-up is kept", json.loads(Path(data, "pads.json").read_text()), [[9, 50], [9, 41], [9, 60]])
        focus = next(i for i, c in enumerate(rows) if c["id"] == invoke("view")["focus"])
        check("other keys still play the selected sound", recorded(lambda: send((0, 36, 127))), [(focus, 1.0)])
        click("Forget it")
        check("it can be forgotten", invoke("view")["pads"], {"known": 0, "learning": None})
    finally:
        controller.kill()
    synth = subprocess.Popen([ROOT / "target/release/examples/virtual_synth"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
    got = []
    threading.Thread(target=lambda: [got.append((float(line.split()[0]), [int(n) for n in line.split()[1:]])) for line in synth.stdout], daemon=True).start()
    def from_synth(*messages, down=0.06):
        for m in messages:
            synth.stdin.write(" ".join(map(str, m)) + "\n")
            synth.stdin.flush()
            time.sleep(down)
    def what_it_gets(act, wait=0.15):
        got.clear()
        act()
        time.sleep(wait)
        return [m for _, m in got]
    before_synth = invoke("view")["project"]
    try:
        for _ in range(60):
            if invoke("view")["synths"] and any("Test synth" in k for k in invoke("view")["keyboards"]):
                break
            time.sleep(0.1)
        time.sleep(0.3)
        check("a synth that is plugged in gets a button", js("return [...document.querySelectorAll('.adders button')].map((b)=>b.textContent)"), ["Synth", "Test synth"])
        js("[...document.querySelectorAll('.adders button')][1].click()")
        time.sleep(0.4)
        row = invoke("view")["project"]["channels"][-1]
        invoke("focus_channel", {"channel": row["id"]})
        check("which adds a row for it", [row["name"], row["external"]["channel"]], ["Test synth", 0])
        js("[...document.querySelectorAll('.name .sound')].at(-1).click()")
        time.sleep(1.2)
        check("clicking the row plays it", [m[:2] for _, m in got], [[144, 60], [128, 60]])
        set_select = "const e=[...document.querySelectorAll('.instrument label')].find((l)=>l.textContent.startsWith(arguments[0])).querySelector('select');e.value=arguments[1];e.dispatchEvent(new Event('change',{bubbles:true}))"
        js(set_select, "MIDI channel", "2")
        time.sleep(0.8)
        check("a preset is chosen on its channel", what_it_gets(lambda: js(set_select, "Preset", "9"))[:2], [[194, 9], [146, 60, 102]])
        if len(sys.argv) > 31:
            Path(sys.argv[31]).write_bytes(base64.b64decode(call("GET", f"/session/{session}/screenshot")))
        for step in range(0, 16, 2):
            invoke("edit", {"command": {"type": "setStep", "pattern": 1, "channel": row["id"], "step": step, "velocity": 0.8}, "gesture": True})
        time.sleep(1)
        got.clear()
        invoke("play")
        time.sleep(5)
        invoke("stop")
        time.sleep(0.4)
        starts = [t for t, m in got if m[0] == 146]
        eighth = 30 / before_synth["tempo"]
        # The first one can come while the engine is still finding out when sound is heard.
        off = [abs(t - starts[1] - i * eighth) * 1000 for i, t in enumerate(starts[1:])]
        middle = sorted(off)[len(off) // 2]
        print(f"     {len(starts)} notes, {middle:.2f} ms off in the middle, {max(off):.2f} ms at worst")
        check("it plays in time", [len(starts) > 12, max(off) < 5], [True, True])
        down = [0]
        for _, m in got:
            down.append(down[-1] + {146: 1, 130: -1}.get(m[0], 0))
        check("and every note ends", [down[-1], max(down) <= 2], [0, True])
        check("its own keys are not sent back to it", what_it_gets(lambda: from_synth([144, 72, 100], [128, 72, 0])), [])
        rows.append(row)
        check("but they are recorded", recorded(lambda: from_synth([144, 72, 127], [128, 72, 0])), [(len(rows) - 1, 1.0)])
        rows.pop()
        send_pads = lambda *m: (controller2.stdin.write(" ".join(map(str, m)) + "\n"), controller2.stdin.flush(), time.sleep(0.06))
        controller2 = subprocess.Popen([ROOT / "target/release/examples/virtual_pads"], stdin=subprocess.PIPE, text=True)
        try:
            for _ in range(60):
                if any("Test pads" in k for k in invoke("view")["keyboards"]):
                    break
                time.sleep(0.1)
            check("another keyboard plays it", [m[0] for m in what_it_gets(lambda: (send_pads(0, 80, 100), send_pads(0, 80, 0)))], [146, 130])
            check("the pedal holds its notes", [m[0] for m in what_it_gets(lambda: (send_pads(176, 64, 127), send_pads(0, 81, 100), send_pads(0, 81, 0)))], [146])
            check("until it is lifted", [m[0] for m in what_it_gets(lambda: send_pads(176, 64, 0))], [130])
            check("the wheels move it", what_it_gets(lambda: (send_pads(224, 0, 96), send_pads(176, 1, 127))), [[226, 0, 96], [178, 1, 127]])
            what_it_gets(lambda: (send_pads(224, 0, 64), send_pads(176, 1, 0)))
            right_click = lambda find: (js(find + ".dispatchEvent(new MouseEvent('contextmenu',{bubbles:true,cancelable:true,clientX:300,clientY:300}))"), time.sleep(0.2))
            FADER = "[...document.querySelectorAll('.mixer .automatable')].find((e)=>e.querySelector('[aria-label=\"Kick volume\"]'))"
            volume = lambda: round(invoke("view")["project"]["mixer"]["tracks"][0]["gain"], 2)
            right_click(FADER)
            click("Link a MIDI knob")
            time.sleep(0.2)
            check("linking asks for a knob", js("return document.querySelector('.popup')?.textContent"), "Turn a knob on your controller to link it to Kick volume.")
            if len(sys.argv) > 32:
                Path(sys.argv[32]).write_bytes(base64.b64decode(call("GET", f"/session/{session}/screenshot")))
            send_pads(178, 21, 127)
            time.sleep(0.4)
            check("the first one that turns is linked", [js(f"return !!{FADER}.querySelector('i.linked')"), js("return !document.querySelector('.popup')"), invoke("view")["project"]["knobs"][0]["knob"]], [True, True, {"channel": 2, "number": 21}])
            check("which is said until it is dismissed", js("return document.querySelector('.error.info span')?.textContent"), "The knob now moves Kick volume. It takes over once you turn it past where the control is.")
            js("document.querySelector('.error.info button').click()")
            old = volume()
            send_pads(178, 21, 120)
            time.sleep(0.2)
            check("it does not make the volume jump", volume(), old)
            for value in range(110, 19, -10):
                send_pads(178, 21, value)
            time.sleep(0.2)
            check("but takes over when it gets there", volume(), round(20 / 127 * 1.5, 2))
            click("Undo")
            check("one undo takes the whole turn back", volume(), old)
            right_click(FADER)
            click("Unlink the MIDI knob")
            time.sleep(0.3)
            check("it can be unlinked", [invoke("view")["project"].get("knobs", []), js(f"return !!{FADER}.querySelector('i.linked')")], [[], False])
            # The devices window.
            click("MIDI: Test pads, Test synth")
            time.sleep(0.4)
            listed = lambda: js("return [...document.querySelectorAll('.devices li')].map((l)=>[l.querySelector('b').textContent,l.querySelector('.last').textContent,l.querySelectorAll('input').length])")
            check("all devices are listed", [[n, c] for n, _, c in listed()], [["Test pads", 1], ["Test synth", 2]])
            send_pads(178, 21, 90)
            time.sleep(0.4)
            check("with what was done on them", listed()[0][1], "Knob 21 at 90 on channel 3")
            tick = lambda n: (js("document.querySelectorAll('.devices input')[arguments[0]].click()", n), time.sleep(0.4))
            tick(0)
            check("one can be ignored", [m[0] for m in what_it_gets(lambda: (send_pads(0, 80, 100), send_pads(0, 80, 0)))], [])
            check("which still shows what it does", listed()[0][1], "G♯5 on channel 1")
            tick(0)
            check("and used again", [m[0] for m in what_it_gets(lambda: (send_pads(0, 80, 100), send_pads(0, 80, 0)))], [146, 130])
            tick(2)
            if len(sys.argv) > 34:
                Path(sys.argv[34]).write_bytes(base64.b64decode(call("GET", f"/session/{session}/screenshot")))
            click("Done")
            time.sleep(2.2)
            got.clear()
            invoke("play")
            time.sleep(4)
            invoke("stop")
            time.sleep(0.4)
            said = [m[0] for _, m in got if m[0] >= 248]
            pulses = [t for t, m in got if m == [248]]
            length = 60 / before_synth["tempo"] / 24
            off = sorted(abs(t - pulses[24] - i * length) * 1000 for i, t in enumerate(pulses[24:]))
            print(f"     {len(pulses)} pulses, {off[len(off) // 2]:.2f} ms off in the middle, {off[-1]:.2f} ms at worst")
            check("a device can follow the tempo", [said[0], said[-1], set(said[1:-1]), off[-1] < 5], [250, 252, {248}, True])
            invoke("set_midi_device", {"name": next(d["name"] for d in invoke("midi_devices") if d["clock"]), "on": True, "clock": False})
            # Movements are recorded into the song, whoever makes them.
            untouched, selected = invoke("view")["project"], invoke("view")["focus"]
            controls = lambda: {c["automation"]["target"]["type"]: c for c in invoke("view")["project"]["song"]["clips"] if "automation" in c}
            click("Song")
            time.sleep(0.2)
            invoke("focus_channel", {"channel": untouched["channels"][0]["id"]})
            click("Record")
            time.sleep(0.4)
            check("recording movements plays the song", [invoke("transport")["playing"], invoke("view")["recording"]], [True, True])
            for i in range(11):
                js(f"const f=document.querySelector('[aria-label=\"Kick volume\"]');Object.getOwnPropertyDescriptor(HTMLInputElement.prototype,'value').set.call(f,f.max*{0.5 - i * 0.04});f.dispatchEvent(new Event('input',{{bubbles:true}}))")
                send_pads(224, 0, 64 + i * 6)
                time.sleep(0.03)
            time.sleep(0.2)
            check("the controls follow meanwhile", invoke("view")["project"]["mixer"]["tracks"][0]["gain"] < 0.5, True)
            if len(sys.argv) > 33:
                Path(sys.argv[33]).write_bytes(base64.b64decode(call("GET", f"/session/{session}/screenshot")))
            click("Record")
            time.sleep(0.4)
            send_pads(224, 0, 64)
            made = controls()
            check("the fader and the pitch wheel are in the song", sorted(made), ["bend", "trackGain"])
            curve = {k: [p["value"] for p in c["automation"]["points"]] for k, c in made.items()}
            check("as they were moved", [curve["trackGain"][-1] < 0.15, curve["bend"][0], curve["bend"][-1] > 0.95, all(len(v) < 32 for v in curve.values())], [True, 0.5, True, True])
            check("their own settings stay", invoke("view")["project"]["mixer"], untouched["mixer"])
            check("and the song plays on", [invoke("transport")["playing"], invoke("view")["recording"]], [True, False])
            click("Stop")
            click("Undo")
            check("one undo takes the recording away", invoke("view")["project"], untouched)
            # Each pass over a loop is kept, and heard the next time around.
            invoke("set_loop", {"range": [0, 3840]})
            click("Record")
            time.sleep(0.3)
            invoke("edit", {"command": {"type": "setMasterGain", "gain": 0.3}, "gesture": True})
            for _ in range(40):
                if controls():
                    break
                time.sleep(0.1)
            check("a pass over a loop is kept while recording goes on", [sorted(controls()), invoke("view")["recording"], invoke("view")["project"]["mixer"]["master_gain"]], [["master"], True, untouched["mixer"]["master_gain"]])
            invoke("edit", {"command": {"type": "setTrackPan", "track": untouched["mixer"]["tracks"][0]["id"], "pan": 0.5}, "gesture": True})
            click("Stop")
            time.sleep(0.2)
            check("the next adds to it, also when the song is stopped", [sorted(controls()), invoke("view")["recording"]], [["master", "trackPan"], False])
            click("Undo")
            check("undo takes back one pass", sorted(controls()), ["master"])
            click("Undo")
            invoke("set_loop", {"range": None})
            check("and then the other", invoke("view")["project"], untouched)
            invoke("focus_channel", {"channel": selected})
            click("Beat")
            time.sleep(0.3)
        finally:
            controller2.stdin.close()
            controller2.wait()
        synth.stdin.close()
        synth.wait()
        for _ in range(60):
            if not invoke("view")["synths"]:
                break
            time.sleep(0.1)
        check("unplugging it is noticed", js("return document.querySelector('.instrument .hint').textContent"), "Connect it by USB and switch it on.")
        for _ in range(16):
            if invoke("view")["project"] == before_synth:
                break
            click("Undo")
        check("undo takes all of it away", invoke("view")["project"] == before_synth, True)
    finally:
        synth.kill()
    # A loop of one bar with hits on steps 1, 5, 7 and 13. The last one is a quiet, high one.
    beat = 60 / invoke("view")["project"]["tempo"]
    struck = [(0, 60, 0.8), (1, 1800, 0.6), (1.5, 60, 0.7), (3, 7000, 0.3)]
    sound = [sum(v * math.exp(-14 * (t - b * beat)) * math.cos(math.tau * f * (t - b * beat)) for b, f, v in struck if t >= b * beat) for t in (i / 24000 for i in range(round(4 * beat * 24000)))]
    with wave.open(str(Path(data, "Break.wav")), "wb") as w:
        w.setparams((1, 2, 24000, 0, "NONE", ""))
        w.writeframes(b"".join(struct.pack("<h", round(max(-1, min(1, x)) * 32000)) for x in sound))
    before_chop = invoke("view")["project"]
    invoke("add_file", {"path": str(Path(data, "Break.wav"))})
    source = invoke("view")["project"]["channels"][-1]
    # Any edit from the app itself shows the new row.
    click("Forget it") if js("return document.querySelector('.pads').textContent.includes('Forget it')") else click("Set up a controller")
    click("Cancel") if js("return !!document.querySelector('.pads [role=status]')") else None
    js("[...document.querySelectorAll('.name .sound')].find((b)=>b.textContent==='Break').click()")
    time.sleep(0.4)
    # Editing it.
    sound_of = lambda: next(c for c in invoke("view")["project"]["channels"] if c["id"] == source["id"])["sample"]
    lasting = lambda: invoke("sound_seconds", {"hash": sound_of()["hash"]})
    click("Edit…")
    time.sleep(0.5)
    shown = lambda: js("return document.querySelector('.edit .hint')?.textContent")
    bar = 4 * beat
    check("a sound opens for editing at its full length", shown(), f"Drag the two lines to choose the part to keep. It will last {bar:.2f} s.")
    x, y, w, h = js("const r=document.querySelector('.edit canvas').getBoundingClientRect();return [r.x,r.y,r.width,r.height]")
    point = lambda part: {"type": "pointerMove", "duration": 40, "x": round(x + w * part), "y": round(y + h / 2)}
    pointer = lambda *steps: (call("POST", f"/session/{session}/actions", {"actions": [{"type": "pointer", "id": "mouse", "parameters": {"pointerType": "mouse"}, "actions": list(steps)}]}), time.sleep(0.3))
    down_, up_ = {"type": "pointerDown", "button": 0}, {"type": "pointerUp", "button": 0}
    pointer(point(0.998), down_, point(0.5), up_)
    pick = lambda label, value: (js("const s=document.querySelector('.edit [aria-label=\"'+arguments[0]+'\"]');s.value=arguments[1];s.dispatchEvent(new Event('change',{bubbles:true}))", label, value), time.sleep(0.3))
    pick("Lasts", "1")
    turn = lambda label, by: (js("document.querySelector('.edit [role=slider][aria-label=\"'+arguments[0]+'\"]').focus()", label), [press(by) for _ in range(3)])
    turn("Pitch", "\ue013")
    turn("Fade out", "\ue013")
    js("document.querySelector('.edit input[type=checkbox]').click()")
    time.sleep(0.2)
    click("Hear it")
    time.sleep(0.5)
    if len(sys.argv) > 35:
        Path(sys.argv[35]).write_bytes(base64.b64decode(call("GET", f"/session/{session}/screenshot")))
    click("Apply")
    time.sleep(1)
    made_by = sound_of()["made"]["edit"]
    check("the edit closes when it is applied", js("return !!document.querySelector('.edit')"), False)
    check("half of the loop is stretched to a bar", [abs(made_by["to"] - bar / 2) < 0.03, round(lasting() / bar, 2), sound_of()["made"]["from"] == source["sample"]["hash"]], [True, 1, True])
    check("and is tuned, faded and reversed", [made_by["tune"] > 0, made_by["fade_out"] > 0, made_by["reverse"]], [True, True, True])
    click("Edit…")
    time.sleep(0.5)
    check("editing it again starts from the original", [js("return document.querySelector('.edit input[type=checkbox]').checked"), abs(float(shown().split()[-2]) - bar) < 0.02], [True, True])
    click("Undo all changes")
    click("Apply")
    time.sleep(0.5)
    check("all changes can be taken back", sound_of(), source["sample"])
    click("Undo")
    click("Undo")
    check("undo takes edits back too", sound_of(), source["sample"])
    click("Chop…")
    time.sleep(0.5)
    cut_into = lambda: js("return document.querySelector('.chop canvas')?.ariaLabel")
    check("a loop is cut at its hits, and its length is recognised", [cut_into(), js("return document.querySelector('.chop label:nth-of-type(3) select').value")], ["Break, cut into 4 pieces", "1"])
    x, y, w, h = js("const r=document.querySelector('.chop canvas').getBoundingClientRect();return [r.x,r.y,r.width,r.height]")
    point = lambda part: {"type": "pointerMove", "duration": 40, "x": round(x + w * part), "y": round(y + h / 2)}
    pointer = lambda *steps: (call("POST", f"/session/{session}/actions", {"actions": [{"type": "pointer", "id": "mouse", "parameters": {"pointerType": "mouse"}, "actions": list(steps)}]}), time.sleep(0.3))
    down_, up_ = {"type": "pointerDown", "button": 0}, {"type": "pointerUp", "button": 0}
    pointer(point(0.9), down_, up_, down_, up_)
    check("a double-click adds a cut", cut_into(), "Break, cut into 5 pieces")
    pointer(point(0.9), down_, point(0.8), up_)
    if len(sys.argv) > 30:
        Path(sys.argv[30]).write_bytes(base64.b64decode(call("GET", f"/session/{session}/screenshot")))
    click("Make 5 pieces")
    time.sleep(0.4)
    p = invoke("view")["project"]
    made = [c for c in p["channels"] if c.get("group")]
    check("each piece is a row, on one shared track", [[c["name"] for c in made], len({c["track"] for c in made}), len(p["mixer"]["tracks"]) - len(before_chop["mixer"]["tracks"])], [[f"Break {i}" for i in range(1, 6)], 1, 2])
    placed = [p["patterns"][0]["notes"][str(c["id"])][0]["start"] for c in made]
    check("they play where they were in the loop", [abs(a - b) < 40 for a, b in zip(placed, [0, 960, 1440, 2880, 3072])], [True] * 5)
    check("the loop itself is muted", next(c for c in p["channels"] if c["id"] == source["id"])["muted"], True)
    check("and the pieces are on the pads", js("return [12,13,14,15,8,9].map((i)=>document.querySelectorAll('.pad')[i].querySelector('span')?.textContent??'')"), [*(f"Break {i}" for i in range(1, 6)), ""])
    sizes = lambda: [invoke("sound_seconds", {"hash": c["sample"]["hash"]}) for c in invoke("view")["project"]["channels"] if c.get("group")]
    was, slow = sizes(), invoke("view")["project"]["tempo"]
    js("const t=document.querySelector('[aria-label=Tempo]');t.focus();t.select()")
    for key in [str(round(slow * 1.25))[0], *str(round(slow * 1.25))[1:], "\ue007"]:
        press(key)
    time.sleep(1)
    quick = invoke("view")["project"]["tempo"]
    check("the pieces follow a new tempo", [quick != slow, [round(b * quick / (a * slow), 2) for a, b in zip(was, sizes())]], [True, [1] * 5])
    click("Undo")
    check("one undo brings the old tempo and pieces back", [invoke("view")["project"]["tempo"], sizes()], [slow, was])
    rows = [c for c in p["channels"] if not c["timeline"]]
    check("where the keys play them", recorded(lambda: (hold("x", True), time.sleep(0.1), hold("x", False)))[0][0], rows.index(made[1]))
    click("Undo")
    check("one undo takes all pieces away", [c for c in invoke("view")["project"]["channels"] if c.get("group")], [])
    click("Undo")
    check("and another the loop", invoke("view")["project"], before_chop)
    click("Close pads")
    check("the pads close", js("return !!document.querySelector('.pads')"), False)

    click("Pattern actions")
    click("Duplicate")
    v = invoke("view")
    named = lambda: [p["name"] for p in invoke("view")["project"]["patterns"]]
    before_names = named()
    js("[...document.querySelectorAll('.patterns button')].at(-1).dispatchEvent(new MouseEvent('dblclick',{bubbles:true}))")
    time.sleep(0.2)
    check("double-clicking a pattern lets you name it", js("return document.activeElement.ariaLabel"), "Pattern name")
    for letter in "Hook 1":
        press(letter)
    press("\ue007")
    check("which renames it", [named(), js("return [...document.querySelectorAll('.patterns button')].at(-1).textContent"), invoke("view")["playing"] if "playing" in invoke("view") else False], [[*before_names[:-1], "Hook 1"], "Hook 1", False])
    click("Pattern actions")
    click("Rename pattern")
    press("x")
    press("\ue00c")
    check("Escape keeps the old name", [named()[-1], js("return !!document.querySelector('.patterns input')")], ["Hook 1", False])
    click("Undo")
    check("a new name can be undone", named(), before_names)
    def twice(what, text):
        js("[...document.querySelectorAll(arguments[0])].find((e)=>e.textContent===arguments[1]).dispatchEvent(new MouseEvent('dblclick',{bubbles:true}))", what, text)
        time.sleep(0.2)
    def write(text):
        for letter in text:
            press(letter)
        press("\ue007")
    def called():
        p = invoke("view")["project"]
        row = p["channels"][0]
        return [row["name"], next(t["name"] for t in p["mixer"]["tracks"] if t["id"] == row["track"])]
    old = called()
    twice(".sound", old[0])
    write("Boom")
    check("a row can be renamed, and its track follows", called(), ["Boom", "Boom"])
    twice(".strip strong", "Boom")
    check("a track's name can be typed", js("return document.activeElement.ariaLabel"), "Track name")
    write("Low end")
    twice(".sound", "Boom")
    write("Thud")
    check("a track keeps a name of its own", called(), ["Thud", "Low end"])
    for wanted, field in [("rename pattern", "Pattern name"), ("rename thud", "Row name"), ("rename low end track", "Track name")]:
        js("dispatchEvent(new KeyboardEvent('keydown',{key:'k',code:'KeyK',ctrlKey:true}))")
        time.sleep(0.3)
        write(wanted)
        check(f"the action search opens it: {field}", js("return document.activeElement.ariaLabel"), field)
        press("\ue00c")
    for _ in range(3):
        click("Undo")
    check("these can be undone as well", called(), old)
    v = invoke("view")
    check("duplicate makes a second pattern", len(v["project"]["patterns"]), 2)
    check("unsaved work is flagged", v["dirty"], True)
    click("Song")
    def lane(points):
        r = js("const v=document.querySelector('.timeline'),r=v.getBoundingClientRect();return [r.x-v.scrollLeft,r.y,Number(v.dataset.zoom),Number(v.dataset.lane)]")
        at = lambda p: {"type": "pointerMove", "duration": 40, "x": round(r[0] + p[0] * 3840 * r[2]), "y": round(r[1] + 24 + p[1] * r[3] + 8)}
        moves = [at(points[0]), {"type": "pointerDown", "button": 0}, *map(at, points[1:]), {"type": "pointerUp", "button": 0}]
        call("POST", f"/session/{session}/actions", {"actions": [{"type": "pointer", "id": "mouse", "parameters": {"pointerType": "mouse"}, "actions": moves}]})
        time.sleep(0.4)
    clips = lambda: [[c["lane"], c["start"] / 3840, c["length"] / 3840] for c in invoke("view")["project"]["song"]["clips"]]
    lane([(0.5, 0)])
    lane([(2.5, 1)])
    check("clicking lanes places clips on bars", clips(), [[0, 0, 1], [1, 2, 1]])
    lane([(2.4, 1), (4.4, 2)])
    check("dragging moves a clip", clips()[1], [2, 4, 1])
    lane([(4.96, 2), (6.96, 2)])
    check("dragging the edge loops it", clips()[1], [2, 4, 3])
    check("shared notes are pointed out", js("return document.querySelector('.linked').textContent").startswith("⧉ 2 clips"), True)
    def double(bar, row):
        r = js("const v=document.querySelector('.timeline'),r=v.getBoundingClientRect();return [r.x-v.scrollLeft,r.y,Number(v.dataset.zoom),Number(v.dataset.lane)]")
        there = {"type": "pointerMove", "duration": 40, "x": round(r[0] + bar * 3840 * r[2]), "y": round(r[1] + 24 + row * r[3] + 8)}
        press2 = [{"type": "pointerDown", "button": 0}, {"type": "pointerUp", "button": 0}, {"type": "pause", "duration": 120}]
        call("POST", f"/session/{session}/actions", {"actions": [{"type": "pointer", "id": "mouse", "parameters": {"pointerType": "mouse"}, "actions": [there, *press2, *press2]}]})
        time.sleep(0.5)
    tab = lambda: js("return document.querySelector('[role=tab][aria-selected=true]').textContent")
    double(9.5, 3)
    check("double-clicking an empty place only adds a clip", [tab(), len(clips())], ["Song", 3])
    invoke("undo")
    time.sleep(0.2)
    invoke("focus_channel", {"channel": invoke("view")["project"]["channels"][0]["id"]})
    click("Notes")
    was = tab()
    click("Song")
    double(4.5, 2)
    v = invoke("view")
    check("double-clicking a clip opens its pattern in Beat", [was, tab(), v["pattern"] == v["project"]["song"]["clips"][1]["pattern"]], ["Notes", "Beat", True])
    click("Song")
    lane([(4.5, 2)])
    before = len(invoke("view")["project"]["patterns"])
    click("Make unique")
    v = invoke("view")["project"]
    check("make unique gives the clip its own pattern", [len(v["patterns"]) - before, len({c["pattern"] for c in v["song"]["clips"]})], [1, 2])
    click("Play")
    time.sleep(1)
    check("the song plays", invoke("transport")["playing"] and invoke("transport")["song"], True)
    click("Stop")
    if len(sys.argv) > 4:
        Path(sys.argv[4]).write_bytes(base64.b64decode(call("GET", f"/session/{session}/screenshot")))
    # A two-bar loop played at 95 BPM, for a project at 90.
    folder = tempfile.mkdtemp(prefix="smoke-")
    with wave.open(f"{folder}/Loop.wav", "wb") as w:
        w.setparams((1, 2, 44100, 0, "NONE", ""))
        w.writeframes(b"".join(struct.pack("<h", int(20000 * math.exp(-(i % 13926) / 3000) * math.sin(i * 0.03))) for i in range(int(44100 * 480 / 95))))
    if js("return !!document.querySelector('.browser')"):
        click("Sounds")
    js("localStorage.setItem('folder',arguments[0]);localStorage.setItem('browsing',arguments[0])", folder)
    click("Sounds")
    time.sleep(0.5)
    mouse = lambda steps: (call("POST", f"/session/{session}/actions", {"actions": [{"type": "pointer", "id": "mouse", "parameters": {"pointerType": "mouse"}, "actions": steps}]}), time.sleep(0.5))
    go = lambda x, y: {"type": "pointerMove", "duration": 60, "x": round(x), "y": round(y)}
    press_, lift = {"type": "pointerDown", "button": 0}, {"type": "pointerUp", "button": 0}
    song = lambda: invoke("view")["project"]
    clip = lambda kind: [c for c in song()["song"]["clips"] if kind in c]
    file = js("const r=document.querySelector('[data-file]').getBoundingClientRect();return [r.x+20,r.y+8]")
    lanes = js("const v=document.querySelector('.timeline'),r=v.getBoundingClientRect();return [r.x,r.y,Number(v.dataset.zoom),Number(v.dataset.lane)]")
    spot = lambda bar, lane, y: go(lanes[0] + bar * 3840 * lanes[2], lanes[1] + 24 + lane * lanes[3] + y)
    tracks = len(song()["mixer"]["tracks"])
    mouse([go(*file), press_, go(file[0] + 30, file[1] + 30), spot(1.4, 3, 30), lift])
    check("dragging a loop onto a lane fits it to the tempo", [[c["lane"], c["start"] / 3840, c["length"] / 3840, c["audio"]["fit"] / 3840] for c in clip("audio")], [[3, 1, 2, 2]])
    check("it gets a mixer track but stays out of the beat", [len(song()["mixer"]["tracks"]) - tracks, song()["channels"][-1]["timeline"]], [1, True])
    mouse([spot(2, 3, 8), press_, lift])
    check("its change of speed is shown", "95% speed, −0.9 st" in js("return document.querySelector('.clipTools').textContent"), True)
    mouse([spot(2, -0.2, 0), press_, lift])
    click("Split")
    check("split cuts at the playhead", [[c["start"] / 3840, c["length"] / 3840, round(c["audio"]["offset"], 2)] for c in clip("audio")], [[1, 1, 0], [2, 1, 2.53]])
    mouse([spot(2.5, 3, 8), press_, lift])
    pieces_before = [c["audio"] for c in clip("audio")]
    click("Edit…")
    time.sleep(0.6)
    js("document.querySelector('.edit input[type=checkbox]').click()")
    js("const s=document.querySelector('.edit [aria-label=Lasts]');s.value='2';s.dispatchEvent(new Event('change',{bubbles:true}))")
    time.sleep(0.3)
    click("Apply")
    time.sleep(1.2)
    edited = clip("audio")
    check("an edited clip lasts the bars that were chosen", [edited[1]["length"] / 3840, edited[1]["audio"]["fit"] / 3840, round(edited[1]["audio"]["seconds"] * song()["tempo"] / 240, 2)], [2, 2, 2])
    check("its pitch stays", "100% speed, +0.0 st" in js("return document.querySelector('.clipTools').textContent"), True)
    check("the other piece is not changed", edited[0]["audio"], pieces_before[0])
    invoke("set_tempo", {"bpm": 120})
    again = clip("audio")[1]["audio"]
    check("it is stretched again for a new tempo", [round(again["seconds"], 2), again["fit"] / 3840], [4, 2])
    click("Undo")
    click("Undo")
    check("one undo brings the clip back", [c["audio"] for c in clip("audio")], pieces_before)
    mouse([spot(2, -0.2, 0), press_, lift])
    click("Add automation")
    click("Master volume")
    a = clip("automation")[0]
    check("automation starts at the playhead's bar", [a["start"] / 3840, a["length"] / 3840, a["automation"]["target"]["type"]], [2, 4, "master"])
    mouse([spot(4, a["lane"], 40), press_, spot(4, a["lane"], lanes[3] - 4), lift])
    points = clip("automation")[0]["automation"]["points"]
    check("dragging the line shapes it", [len(points), points[1]["tick"] / 3840, points[1]["value"] < 0.1], [3, 2, True])
    check("the fader is marked as automated", js("return !!document.querySelector('.master .automatable.on')"), True)
    click("Play")
    time.sleep(1)
    check("audio plays", any(x > 0 for _ in range(20) for x in invoke("transport")["tracks"]), True)
    if len(sys.argv) > 5:
        Path(sys.argv[5]).write_bytes(base64.b64decode(call("GET", f"/session/{session}/screenshot")))
    click("Stop")
    invoke("undo")
    check("undo removes only the last point", len(clip("automation")[0]["automation"]["points"]), 2)
    click("Bass effects")
    for name in ["Compressor", "Reverb"]:
        click("Add effect")
        js("[...document.querySelectorAll('.rack [role=menuitem]')].find(b=>b.textContent===arguments[0]).click()", name)
        time.sleep(0.3)
    chain = lambda: next(t for t in song()["mixer"]["tracks"] if t["name"] == "Bass")["effects"]
    check("effects are added in order", [e["kind"] for e in chain()], ["compressor", "reverb"])
    knob = js("const r=document.querySelectorAll('.unit')[1].querySelector('[role=slider][aria-label=Decay]').getBoundingClientRect();return [r.x+r.width/2,r.y+15]")
    mouse([go(*knob), press_, go(knob[0], knob[1] - 200), lift])
    check("an effect knob turns to its limit", round(chain()[1]["values"]["decay"], 3), 8)
    js("""const s=document.querySelector('[aria-label="Duck from"]');s.value=[...s.options].find(o=>o.text==='Kick').value;s.dispatchEvent(new Event('change',{bubbles:true}))""")
    time.sleep(0.3)
    check("the compressor can follow the kick", chain()[0]["key"], next(t["id"] for t in song()["mixer"]["tracks"] if t["name"] == "Kick"))
    click("Move Reverb earlier")
    check("effects can change places", [e["kind"] for e in chain()], ["reverb", "compressor"])
    if len(sys.argv) > 6:
        Path(sys.argv[6]).write_bytes(base64.b64decode(call("GET", f"/session/{session}/screenshot")))
    click("Bypass Reverb")
    check("an effect can be bypassed", chain()[0]["on"], False)
    check("no error is shown", js("return [...document.querySelectorAll('.error')].map((e)=>e.textContent)"), [])
    if len(sys.argv) > 1:
        Path(sys.argv[1]).write_bytes(base64.b64decode(call("GET", f"/session/{session}/screenshot")))

    unsaved = song()
    time.sleep(3)
    crash()
    start()
    dialog = lambda: js("return document.querySelector('dialog')?.ariaLabel ?? null")
    check("after a crash, unsaved work is offered", dialog(), "Unsaved work was found")
    if len(sys.argv) > 7:
        Path(sys.argv[7]).write_bytes(base64.b64decode(call("GET", f"/session/{session}/screenshot")))
    check("the safe choice is focused", js("return document.activeElement.textContent"), "Recover")
    # Crashing again before deciding must not lose it.
    crash()
    start()
    js("[...document.querySelectorAll('dialog button')].find(b=>b.textContent==='Recover').click()")
    time.sleep(1.5)
    v = invoke("view")
    check("recovering restores everything", v["project"] == unsaved, True)
    check("its sounds are back and it still counts as unsaved", [v["missing"], v["dirty"], v["unsaved"], dialog()], [[], True, 0, None])
    crash()
    start()
    check("recovered work is protected too", dialog(), "Unsaved work was found")
    delete = "[...document.querySelectorAll('dialog button')].find(b=>b.textContent.startsWith('Delete')).click()"
    js(delete)
    time.sleep(0.3)
    check("deleting asks first", invoke("view")["unsaved"], 1)
    js(delete)
    time.sleep(0.5)
    check("then it is gone", [invoke("view")["unsaved"], dialog()], [0, None])
    crash()

    beat = f"{folder}/My beat"
    subprocess.run([ROOT / "target/release/cli", "demo", beat], check=True)
    start(beat)
    check("a project opens from the command line, with nothing to recover", [invoke("view")["path"], dialog()], [beat, None])
    tempo = lambda: song()["tempo"]
    first = tempo()
    press_ctrl_s = lambda: (js("dispatchEvent(new KeyboardEvent('keydown',{key:'s',code:'KeyS',ctrlKey:true}))"), time.sleep(0.6))
    press_ctrl_s()
    invoke("edit", {"command": {"type": "setTempo", "bpm": 70}, "gesture": False})
    time.sleep(3)
    press_ctrl_s()
    check("saving keeps versions", [v["project"]["tempo"] for v in invoke("versions")], [70, first])
    check("saving in place clears the unsaved mark", invoke("view")["dirty"], False)
    click("Project menu")
    click("Versions")
    js("""const i=document.querySelector('dialog input');Object.getOwnPropertyDescriptor(HTMLInputElement.prototype,'value').set.call(i,'Slow take');i.dispatchEvent(new Event('input',{bubbles:true}))""")
    time.sleep(0.2)
    js("[...document.querySelectorAll('dialog button')].find(b=>b.textContent==='Save version').click()")
    time.sleep(0.6)
    rows = lambda: js("return [...document.querySelectorAll('dialog li b')].map(b=>b.textContent)")
    check("a version can be named", [len(rows()), rows()[0]], [3, "Slow take"])
    if len(sys.argv) > 8:
        Path(sys.argv[8]).write_bytes(base64.b64decode(call("GET", f"/session/{session}/screenshot")))
    js("[...document.querySelectorAll('dialog li button')].at(-1).click()")
    time.sleep(0.6)
    check("an older version can be restored", [tempo(), dialog()], [first, None])
    invoke("undo")
    check("and restoring can be undone", tempo(), 70)

    ctrl_k = lambda: (js("dispatchEvent(new KeyboardEvent('keydown',{key:'k',code:'KeyK',ctrlKey:true}))"), time.sleep(0.3))
    def find(text, enter=True):
        ctrl_k()
        keys = [{"type": t, "value": k} for k in text for t in ("keyDown", "keyUp")]
        call("POST", f"/session/{session}/actions", {"actions": [{"type": "key", "id": "keys", "actions": keys}]})
        time.sleep(0.3)
        if enter:
            press("\ue007")
            time.sleep(0.3)
    find("mute snare track")
    check("the palette runs what was typed", [next(t for t in song()["mixer"]["tracks"] if t["name"] == "Snare")["muted"], dialog()], [True, None])
    find("tempo 84")
    check("typing a number sets the tempo", tempo(), 84)
    find("show song")
    find("bar 3")
    check("it can jump to a bar", invoke("transport")["position"], 7680)
    find("edit keys notes")
    check("it opens a sound's notes from the song", js("return document.querySelector('.rollView')?.ariaLabel"), "Keys notes")
    before = melody(8)
    find("select all notes")
    find("delete selected")
    check("the open editor adds its own actions", [len(before) > 0, melody(8)], [True, []])
    invoke("undo")
    find("add delay kick")
    check("adding an effect shows it", js("return document.querySelector('.rack')?.ariaLabel"), "Kick effects")
    find("send kick room")
    track = lambda name: next(t for t in song()["mixer"]["tracks"] if t["name"] == name)
    check("a track can feed a shared effect", track("Kick")["sends"], {str(track("Room")["id"]): 0.25})
    js("document.querySelector('.addShared').click()")
    time.sleep(0.3)
    if len(sys.argv) > 10:
        Path(sys.argv[10]).write_bytes(base64.b64decode(call("GET", f"/session/{session}/screenshot")))
    seen = "const e=[...document.querySelectorAll('.mixer [role=menuitem]')].find(b=>b.textContent==='Shared delay'),r=e.getBoundingClientRect(),h=document.elementFromPoint(r.x+r.width/2,r.y+r.height/2);"
    check("the shared effect menu is on screen", js(seen + "return h===e"), True)
    js(seen + "e.click()")
    time.sleep(0.5)
    check("adding a shared effect shows what feeds it", [js("return document.querySelector('.rack')?.ariaLabel"), js("return document.querySelectorAll('.sends [role=slider]').length")], ["Delay effects", 11])
    x, y = js("const r=document.querySelector('.sends [role=slider][aria-label=Snare]').getBoundingClientRect();return [r.x+r.width/2,r.y+15]")
    move = lambda y: {"type": "pointerMove", "duration": 60, "x": round(x), "y": round(y)}
    call("POST", f"/session/{session}/actions", {"actions": [{"type": "pointer", "id": "mouse", "parameters": {"pointerType": "mouse"}, "actions": [move(y), {"type": "pointerDown", "button": 0}, move(y - 200), {"type": "pointerUp", "button": 0}]}]})
    time.sleep(0.3)
    check("its knobs set how much each track sends", track("Snare")["sends"].get(str(track("Delay")["id"])), 1)
    if len(sys.argv) > 10:
        Path(sys.argv[10]).with_suffix(".2.png").write_bytes(base64.b64decode(call("GET", f"/session/{session}/screenshot")))
    find("remove shared delay")
    check("removing it clears what fed it", [len(track("Snare")["sends"]), js("return document.querySelectorAll('.rack').length")], [1, 0])
    find("versions")
    check("an action can open another dialog", dialog(), "Versions")
    js("document.querySelector('dialog').close()")
    time.sleep(0.3)
    find("snare", False)
    if len(sys.argv) > 9:
        Path(sys.argv[9]).write_bytes(base64.b64decode(call("GET", f"/session/{session}/screenshot")))
    press("\ue00c")
    check("Escape closes the palette", dialog(), None)

    invoke("edit", {"command": {"type": "setMasterGain", "gain": 0}, "gesture": False})
    find("show song")
    click("Record")
    check("without an input it records movements", [invoke("view")["recording"], invoke("view")["taking"]], [True, None])
    was = invoke("view")["project"]
    click("Record")
    check("which adds nothing if nothing moved", [invoke("view")["recording"], invoke("view")["project"] == was], [False, True])
    click("Stop")
    js("const s=document.querySelector('[aria-label=\"Audio input\"]');s.value=[...s.options].find(o=>o.value.includes(arguments[0])).value;s.dispatchEvent(new Event('change',{bubbles:true}))", sink)
    time.sleep(1)
    js("const s=document.querySelector('[aria-label=\"Input side\"]');s.value='left';s.dispatchEvent(new Event('change',{bubbles:true}))")
    find("show beat")
    find("show song")
    check("the input and its side are kept when looking elsewhere", [invoke("view")["input"] is not None, js("return document.querySelector('[aria-label=\"Input side\"]').value")], [True, "left"])
    click("Metronome")
    find("bar 13")
    time.sleep(0.3)
    click("Record")
    time.sleep(1)
    check("it counts in from the playhead's bar", [invoke("view")["taking"] / 3840, invoke("transport")["position"] / 3840, invoke("transport")["playing"]], [12, 12, True])
    # One bar of count-in at 84 BPM lasts 2.9 seconds; then record for about two bars.
    time.sleep(7)
    check("the song keeps going past its end", invoke("transport")["position"] / 3840 > 13, True)
    check("the timeline shows the recording", js("const v=document.querySelector('.timeline'),x=arguments[0]*Number(v.dataset.zoom)-v.scrollLeft;return x>0&&x<v.clientWidth", invoke("transport")["position"]), True)
    check("the project cannot change place meanwhile", "Stop recording first" in str(invoke("seek", {"tick": 0})), True)
    if len(sys.argv) > 11:
        Path(sys.argv[11]).write_bytes(base64.b64decode(call("GET", f"/session/{session}/screenshot")))
    click("Stop")
    time.sleep(0.8)
    take = next(c for c in song()["song"]["clips"] if c.get("audio"))
    channel = next(c for c in song()["channels"] if c["id"] == take["audio"]["channel"])
    check("the take is on the song where it was recorded", [channel["name"], take["start"] / 3840, take["audio"]["fit"], 4 < take["audio"]["seconds"] < 6.5], ["Recording 1", 12, None, True])
    # The metronome was recorded back, so its first click shows how well the take lines up.
    shape = invoke("waveform", {"hash": channel["sample"]["hash"]})["levels"]
    first = next(i for i, x in enumerate(shape) if x > 0.05) / len(shape) * take["audio"]["seconds"]
    check("it lines up with the beat", first < 0.005, True)
    check("the playhead goes back to its start", invoke("transport")["position"] / 3840, 12)
    # Loop two empty bars, and let the metronome record itself over several passes.
    lanes = js("const v=document.querySelector('.timeline'),r=v.getBoundingClientRect();return [r.x,r.y,Number(v.dataset.zoom),Number(v.dataset.lane),v.scrollLeft]")
    along = lambda bar: go(lanes[0] + bar * 3840 * lanes[2] - lanes[4], lanes[1] + 10)
    mouse([along(15.3), press_, along(15.8), along(16.6), lift])
    check("dragging along the bar numbers sets a loop", [invoke("view")["cycle"], invoke("transport")["position"] / 3840], [[15 * 3840, 17 * 3840], 15])
    js("const c=[...document.querySelectorAll('.tools input[type=checkbox]')][0];if(c.checked)c.click()")
    invoke("edit", {"command": {"type": "setTempo", "bpm": 240}, "gesture": False})
    click("Record")
    # Each pass lasts two seconds. Stop in the third.
    time.sleep(5)
    check("the loop repeats while recording", 15 <= invoke("transport")["position"] / 3840 < 17, True)
    check("the tempo cannot change meanwhile", "Stop recording first" in str(invoke("edit", {"command": {"type": "setTempo", "bpm": 90}, "gesture": False})), True)
    click("Stop")
    time.sleep(1)
    comp = lambda: next(c for c in song()["song"]["clips"] if (c.get("audio") or {}).get("takes"))
    takes = lambda: [[round(p["from"], 2), p["take"]] for p in comp()["audio"]["takes"]["parts"]]
    check("each pass is a take, and the last whole one plays", [comp()["start"] / 3840, comp()["length"] / 3840, comp()["audio"]["takes"]["count"], takes()], [15, 2, 3, [[0, 1]]])
    shape = invoke("waveform", {"hash": next(c for c in song()["channels"] if c["id"] == comp()["audio"]["channel"])["sample"]["hash"]})["levels"]
    each = len(shape) / comp()["audio"]["seconds"]
    late = [next(i for i in range(int(t * 2 * each) + (0 if t == 0 else -20), len(shape)) if shape[i] > 0.05) / each - t * 2 for t in range(3)]
    check("every take lines up with the beat", all(abs(x) < 0.015 for x in late), True)
    print("     takes are late by", [round(x * 1000, 1) for x in late], "ms")
    waves = js("const r=document.querySelector('.takeWaves canvas').getBoundingClientRect();return [r.x,r.y,r.width]")
    on = lambda part, take: go(waves[0] + part * waves[2], waves[1] + take * 38 + 18)
    mouse([on(0.26, 0), press_, on(0.4, 0), on(0.49, 0), lift])
    check("dragging across a take uses that part of it", takes(), [[0, 1], [0.5, 0], [1, 1]])
    mouse([on(0.8, 2), press_, lift])
    check("clicking a take swaps one part", takes(), [[0, 1], [0.5, 0], [1, 2]])
    if len(sys.argv) > 12:
        Path(sys.argv[12]).write_bytes(base64.b64decode(call("GET", f"/session/{session}/screenshot")))
    click("Take 1")
    check("clicking a name uses the whole take", takes(), [[0, 0]])
    invoke("undo")
    click("Play")
    time.sleep(2.6)
    check("the loop plays on over the result", 15 <= invoke("transport")["position"] / 3840 < 17, True)
    click("Stop")
    check("stopping goes back to the start of the loop", invoke("transport")["position"] / 3840, 15)
    # Record its second bar again. A bar lasts one second.
    mouse([along(16.2), press_, along(16.5), along(16.8), lift])
    check("a part can be marked", invoke("view")["cycle"], [16 * 3840, 17 * 3840])
    whole = song()
    click("Re-record part")
    time.sleep(0.2)
    now = [invoke("view"), invoke("transport")]
    check("it leads in with the bar before", [now[0]["taking"] / 3840, now[0]["punch"], 15 <= now[1]["position"] / 3840 < 16], [15, [16 * 3840, 17 * 3840], True])
    time.sleep(1.1)
    if len(sys.argv) > 23:
        Path(sys.argv[23]).write_bytes(base64.b64decode(call("GET", f"/session/{session}/screenshot")))
    time.sleep(1.9)
    check("it stops by itself", [invoke("view")["taking"], invoke("view")["cycle"]], [None, [16 * 3840, 17 * 3840]])
    here = lambda: sorted([c["start"] / 3840, c["length"] / 3840, c["audio"]["takes"]["count"], c["audio"]["takes"]["parts"][-1]["take"]] for c in song()["song"]["clips"] if (c.get("audio") or {}).get("takes"))
    check("only that part changes, and its old versions are kept", here(), [[15, 1, 3, 2], [16, 1, 4, 3]])
    part = next(c for c in song()["song"]["clips"] if c["start"] == 16 * 3840)["audio"]
    old = next(c for c in song()["song"]["clips"] if c["start"] == 15 * 3840)["audio"]
    of = lambda a: next(c for c in song()["channels"] if c["id"] == a["channel"])
    check("it stays on the same track", [of(part)["name"], of(part)["track"] == of(old)["track"], len(song()["mixer"]["tracks"]) == len(whole["mixer"]["tracks"])], ["Recording 2 part", True, True])
    shape = invoke("waveform", {"hash": of(part)["sample"]["hash"]})["levels"]
    each = len(shape) / part["seconds"]
    begins = part["takes"]["seconds"] * 3
    first = next(i for i in range(int(begins * each), len(shape)) if shape[i] > 0.05) / each - begins
    check("the new part lines up with the beat", abs(first - part["offset"]) < 0.015, True)
    print("     the part is late by", round((first - part["offset"]) * 1000, 1), "ms")
    check("its versions are listed", js("return document.querySelectorAll('.takeNames button').length"), 4)
    if len(sys.argv) > 24:
        Path(sys.argv[24]).write_bytes(base64.b64decode(call("GET", f"/session/{session}/screenshot")))
    click("Re-record part")
    time.sleep(0.3)
    click("Stop")
    time.sleep(0.5)
    check("stopping before the part changes nothing", here(), [[15, 1, 3, 2], [16, 1, 4, 3]])
    click("Undo")
    check("one undo brings the old part back", song() == whole, True)
    js("document.querySelector('button.loop').click()")
    time.sleep(0.3)
    check("the loop can be turned off", invoke("view")["cycle"], None)
    click("Metronome")
    invoke("set_input", {"id": None})
    press_ctrl_s()
    time.sleep(3)
    crash()
    start(beat)
    check("the recording was saved with the project", [invoke("view")["missing"], len([c for c in song()["song"]["clips"] if c.get("audio")]), takes()], [[], 2, [[0, 1], [0.5, 0], [1, 2]]])
    check("work that was saved is not offered after a crash", dialog(), None)
    # A crash in the middle of a recording, in an otherwise saved project.
    invoke("set_input", {"id": f"pulseaudio:{sink}.monitor"})
    find("bar 21")
    invoke("set_metronome", {"on": True})
    dropouts = invoke("transport")["dropouts"]
    invoke("record_audio", {"countIn": False, "nudge": 0})
    time.sleep(7)
    check("storing it does not disturb playback", invoke("transport")["dropouts"] - dropouts, 0)
    crash()
    start()
    check("the recording in progress is offered", "With the recording in progress, 0:0" in js("return document.querySelector('dialog')?.textContent ?? ''"), True)
    js("[...document.querySelectorAll('dialog button')].find(b=>b.textContent==='Recover').click()")
    time.sleep(1.5)
    clips = [c for c in song()["song"]["clips"] if c["start"] == 20 * 3840 and c.get("audio")]
    check("it is back where it was recorded", [len(clips), invoke("view")["path"], invoke("view")["dirty"]], [1, beat, True])
    sound = clips[0]["audio"]
    check("at most the last moments are missing", 4.5 < sound["seconds"] < 7.5, True)
    print("     recovered", round(sound["seconds"], 1), "of about 7 seconds")
    shape = invoke("waveform", {"hash": next(c for c in song()["channels"] if c["id"] == sound["channel"])["sample"]["hash"]})["levels"]
    first = next(i for i, x in enumerate(shape) if x > 0.05) / len(shape) * sound["seconds"]
    check("and it still lines up with the beat", first < 0.005, True)
    crash()
    start(beat)
    check("recovered recordings are protected like any work", dialog(), "Unsaved work was found")
    check("and are part of the project now", [u["recording"] for u in invoke("unsaved")], [None])
    js(delete)
    time.sleep(0.3)
    js(delete)
    time.sleep(0.5)
    # A crash while recording a part again.
    invoke("set_input", {"id": f"pulseaudio:{sink}.monitor"})
    invoke("set_metronome", {"on": True})
    whole = comp()
    invoke("punch_in", {"clip": whole["id"], "from": 16 * 3840, "to": 17 * 3840, "nudge": 0})
    # The lead-in takes a second. It is stored every two, so wait until some of the part is, or until
    # it is over and in the project.
    stored = lambda: max([p.stat().st_size / 8 / 48000 for p in Path(data).rglob("recording.raw")], default=0)
    for _ in range(60):
        time.sleep(0.1)
        if stored() > 1.2 or here() != [[15, 2, 3, 2]]:
            break
    time.sleep(2.2 if stored() < 1.2 else 0.1)
    crash()
    start()
    js("[...document.querySelectorAll('dialog button')].find(b=>b.textContent==='Recover').click()")
    time.sleep(1.5)
    check("a part being recorded again is recovered in its place", here(), [[15, 1, 3, 2], [16, 1, 4, 3]])
    crash()
    start(beat)
    js(delete)
    time.sleep(0.3)
    js(delete)
    time.sleep(0.5)
    check("discarding it leaves the saved recording alone", comp() == whole, True)
    # Hearing yourself. The microphone hears a click every quarter of a second.
    find("show song")
    invoke("set_input", {"id": f"pulseaudio:{sink}.monitor"})
    check("sound that is already playing cannot be played again", "howl" in str(invoke("set_hear", {"track": 0})), True)
    js("const s=document.querySelector('[aria-label=\"Audio input\"]');s.dispatchEvent(new Event('pointerdown',{bubbles:true}))")
    time.sleep(0.8)
    pick = "const s=document.querySelector(arguments[0]);s.value=[...s.options].find(o=>o.value.includes(arguments[1])||o.textContent===arguments[1]).value;s.dispatchEvent(new Event('change',{bubbles:true}))"
    js(pick, '[aria-label="Audio input"]', voice)
    time.sleep(1)
    invoke("set_side", {"side": "both"})
    with wave.open(f"{folder}/clicks.wav", "wb") as w:
        w.setparams((2, 2, 48000, 0, "NONE", ""))
        w.writeframes(b"".join(struct.pack("<hh", *[int(16000 * math.sin(i % 12000 * 0.3) * math.exp(-(i % 12000) / 200))] * 2) for i in range(48000 * 40)))
    players.append(subprocess.Popen(["pw-play", "-P", f"{{ node.name={voice}-play node.autoconnect=false }}", f"{folder}/clicks.wav"]))
    time.sleep(0.7)
    link = lambda a, b: subprocess.run(["pw-link", a, b], check=True)
    link(f"{voice}-play:output_FL", f"{voice}:input_FL")
    link(f"{voice}-play:output_FR", f"{voice}:input_FR")
    edit = lambda **c: invoke("edit", {"command": c, "gesture": False})
    edit(type="setMasterGain", gain=0.8)
    tracks = lambda: song()["mixer"]["tracks"]
    at = next(i for i, t in enumerate(tracks()) if t["name"] == "Bass")
    loudest = lambda: max(invoke("transport")["tracks"][at] for _ in range(40))
    time.sleep(0.5)
    check("the input is not heard unless asked for", [invoke("view")["hear"], loudest() < 1e-4], [None, True])
    edit(type="addEffect", track=tracks()[at]["id"], kind="reverb")
    js(pick, '[aria-label="Hear myself"]', "Bass")
    time.sleep(3)
    check("it is heard through the chosen track", [invoke("view")["hear"], loudest() > 0.01], [tracks()[at]["id"], True])
    if len(sys.argv) > 13:
        Path(sys.argv[13]).write_bytes(base64.b64decode(call("GET", f"/session/{session}/screenshot")))
    js(pick, '[aria-label="Hear myself"]', "Plain")
    time.sleep(1)
    check("it advises headphones", "headphones" in js("return document.querySelector('.info')?.textContent ?? ''"), True)
    js("[...document.querySelectorAll('.info button')].forEach(b=>b.click())")
    # One recorder hears what goes into the microphone on its left and the app on its right.
    players.append(subprocess.Popen(["pw-record", "-P", f"{{ node.name={voice}-both node.autoconnect=false }}", "--format", "f32", "--rate", "48000", f"{folder}/both.raw"]))
    time.sleep(0.7)
    link(f"{voice}-play:output_FL", f"{voice}-both:input_FL")
    link(f"{sink}:monitor_FL", f"{voice}-both:input_FR")
    time.sleep(3)
    shown = invoke("transport")["delay"]
    players[-1].send_signal(signal.SIGINT)
    players[-1].wait()
    both = Path(f"{folder}/both.raw").read_bytes()
    both = both[both.find(b"data") + 8:] if both[:4] == b"RIFF" else both
    both = [f for f in struct.iter_unpack("<ff", both[:len(both) // 8 * 8])]
    starts = lambda side: [i for i in range(100, len(both)) if abs(both[i][side]) > 0.03 and all(abs(both[j][side]) < 0.03 for j in range(max(0, i - 3000), i))]
    said, heard = starts(0)[1:-2], starts(1)
    late = [next(h for h in heard if h >= s) - s for s in said]
    late = [round(x / 48, 1) for x in late]
    print("     heard", late, "ms late; the app says", round(shown, 1))
    check("the delay is short and steady", max(late) < 40 and max(late) - min(late) < 3, True)
    # Counts one more buffer than the recorder does, because that has yet to leave the sound card.
    check("the delay shown is right to within a buffer", -1 < shown - late[-1] < 6.5, True)
    # A recording made while hearing it through a track goes on that track, without its effects.
    js(pick, '[aria-label="Hear myself"]', "Bass")
    count = len(tracks())
    find("bar 31")
    invoke("record_audio", {"countIn": False, "nudge": 0})
    time.sleep(2.5)
    invoke("stop")
    new = song()["channels"][-1]
    check("a recording goes on the track it was heard through", [new["track"], len(tracks())], [tracks()[at]["id"], count])
    shape = invoke("waveform", {"hash": new["sample"]["hash"]})["levels"]
    check("the recording has none of the reverb", sum(x < 0.002 for x in shape) / len(shape) > 0.6, True)
    invoke("set_input", {"id": None})
    check("closing the input stops it", [invoke("view")["hear"], invoke("transport")["delay"]], [None, None])
    # Dropping sounds on the beat, from the browser and from other programs.
    invoke("set_song", {"song": False})
    click("Beat")
    time.sleep(0.3)
    kinds = lambda: [c["name"] for c in song()["channels"] if not c["timeline"]]
    at_row = lambda row: js("const n=[...document.querySelectorAll('.names .name')],r=n[Math.min(arguments[0],n.length-1)].getBoundingClientRect(),o=document.querySelector('.grid canvas').getBoundingClientRect();return [o.x+60,r.y+r.height/2+Math.max(0,arguments[0]-n.length+1)*42]", row)
    file = js("const r=document.querySelector('[data-file]').getBoundingClientRect();return [r.x+20,r.y+8]")
    was, whole = kinds(), song()
    snare = was.index("Snare")
    call("POST", f"/session/{session}/actions", {"actions": [{"type": "pointer", "id": "mouse", "parameters": {"pointerType": "mouse"}, "actions": [go(*file), press_, go(file[0] + 30, file[1] + 30), go(*at_row(snare))]}]})
    time.sleep(0.3)
    check("a dragged sound shows what it would replace", [js("return document.querySelector('.dragged small').textContent"), js("return document.querySelector('.name.target .sound').textContent"), js("return !!document.querySelector('.rowTarget')")], ["Replace Snare", "Snare", True])
    if len(sys.argv) > 15:
        Path(sys.argv[15]).write_bytes(base64.b64decode(call("GET", f"/session/{session}/screenshot")))
    mouse([lift])
    now = song()
    row = lambda p, name: next(c for c in p["channels"] if c["name"] == name and not c["timeline"])
    before, after = row(whole, "Snare"), row(now, "Loop")
    strip = next(t for t in now["mixer"]["tracks"] if t["id"] == after["track"])
    check("dropping it on a row replaces that sound", kinds(), was[:snare] + ["Loop"] + was[snare + 1:])
    check("and keeps its steps, level and effects", [after["id"], after["gain"], now["patterns"] == whole["patterns"], strip["name"], len(strip["effects"])],
          [before["id"], before["gain"], True, "Loop", len(next(t for t in whole["mixer"]["tracks"] if t["id"] == before["track"])["effects"])])
    invoke("undo")
    check("one undo brings the old sound back", song() == whole, True)
    js("dispatchEvent(new Event('focus'))")
    file_event = lambda kind, **p: js("window.__TAURI_INTERNALS__.invoke('plugin:event|emit_to',{target:{kind:'Webview',label:'main'},event:'tauri://drag-'+arguments[0],payload:arguments[1]})", kind, p)
    x, y = at_row(len(was))
    file_event("over", position={"x": x, "y": y})
    time.sleep(0.3)
    check("a file from another program shows where a new row would go", js("return !!document.querySelector('.newRow')"), True)
    file_event("drop", paths=[f"{folder}/Loop.wav"], position={"x": x, "y": y})
    time.sleep(0.5)
    check("and is added there", [kinds(), js("return !!document.querySelector('.newRow')")], [was + ["Loop"], False])
    invoke("undo")
    x, y = at_row(0)
    file_event("drop", paths=[f"{folder}/clicks.wav"], position={"x": x, "y": y})
    time.sleep(0.5)
    check("a file can replace a sound too", kinds()[0], "clicks")
    invoke("undo")
    file_event("drop", paths=[f"{folder}/notes.txt"], position={"x": x, "y": y})
    time.sleep(0.3)
    check("other files are refused with a reason", ["Only sound files" in js("return document.querySelector('.error')?.textContent ?? ''"), song() == whole], [True, True])
    js("document.querySelector('.error button').click()")
    # Layers.
    file = js("const r=document.querySelector('[data-file]').getBoundingClientRect();return [r.x+20,r.y+8]")
    right = js("const g=document.querySelector('.grid').getBoundingClientRect();return g.right-60")
    y = at_row(snare)[1]
    call("POST", f"/session/{session}/actions", {"actions": [{"type": "pointer", "id": "mouse", "parameters": {"pointerType": "mouse"}, "actions": [go(*file), press_, go(file[0] + 30, file[1] + 30), go(right, y)]}]})
    time.sleep(0.3)
    check("the right half of a row adds a layer", [js("return document.querySelector('.dragged small').textContent"), js("return document.querySelector('.rowTarget .on').textContent")], ["Layer on Snare", "Layer on top"])
    if len(sys.argv) > 16:
        Path(sys.argv[16]).write_bytes(base64.b64decode(call("GET", f"/session/{session}/screenshot")))
    mouse([lift])
    time.sleep(0.4)
    stack = lambda: row(song(), "Snare")["layers"]
    check("dropping it there keeps the sound and stacks the new one", [kinds(), [l["sample"]["name"] for l in stack()]], [was, ["Loop"]])
    check("the layers open", js("return [...document.querySelectorAll('.layer .sound')].map((b)=>b.textContent)"), ["Snare", "Loop"])
    drawn = "const c=document.querySelectorAll('.layer canvas')[1],d=c.getContext('2d').getImageData(0,0,c.width,c.height).data;let n=0;for(let i=3;i<d.length;i+=4)n+=d[i]>0;return n>200"
    check("with their waves drawn", js(drawn), True)
    spin = lambda label, y: (lambda b: mouse([go(b[0], b[1]), press_, go(b[0], b[1] - y), lift]))(js("const r=document.querySelector(`.layer [aria-label=\"${arguments[0]}\"]`).getBoundingClientRect();return [r.x+r.width/2,r.y+12]", label))
    spin("Loop start", 30)
    spin("Loop tuning", -30)
    shape = stack()[0]["shape"]
    moved = 0.02 < shape["delay"] < 0.1 and -24 < shape["tune"] < -4
    check("each has its own start and tuning", [moved or shape, row(song(), "Snare")["shape"]["delay"]], [True, 0])
    if len(sys.argv) > 17:
        Path(sys.argv[17]).write_bytes(base64.b64decode(call("GET", f"/session/{session}/screenshot")))
    for layer in (None, 0, 1):
        invoke("preview_channel", {"channel": before["id"], "pitch": 60, "layer": layer})
    js("document.querySelectorAll('.layer [aria-label^=Remove]')[0].click()")
    time.sleep(0.4)
    left = row(song(), "Snare")
    check("removing the first leaves the other", [left["sample"]["name"], left["shape"] == shape, left["layers"]], ["Loop", True, []])
    for _ in range(4):
        invoke("undo")
    check("each step can be undone", song() == whole, True)
    # Instruments.
    Path(folder, "zKit.sfz").write_text("<control> label_key36=Boom\n<global> loop_mode=one_shot lfo1_freq=2\n<region> sample=Loop.wav key=36\n<region> sample=Loop.wav key=38 volume=-6\n")
    invoke("set_song", {"song": False})
    click("Sounds")
    click("Sounds")
    time.sleep(0.5)
    spot_of = lambda name: js("const r=document.querySelector(`[data-file=\"${arguments[0]}\"]`).getBoundingClientRect();return [r.x+20,r.y+8]", name)
    file, to = spot_of("zKit.sfz"), at_row(len(was))
    mouse([go(*file), press_, go(file[0] + 30, file[1] + 30), go(*to), lift])
    time.sleep(0.5)
    kit = song()["channels"][-1]
    check("an instrument can be dropped on the beat", [kit["name"], kit["instrument"]["key"], kit["instrument"]["path"].endswith("zKit.sfz")], ["zKit", 36, True])
    js("[...document.querySelectorAll('.names .sound')].at(-1).click()")
    time.sleep(0.4)
    check("it says what is left out", "Left out: vibrato and tremolo." in js("return document.querySelector('.instrument')?.textContent ?? ''"), True)
    x, y = at_row(len(was))
    mouse([go(x, y), press_, lift])
    steps = lambda: [n["pitch"] for n in song()["patterns"][0]["notes"].get(str(kit["id"]), [])]
    check("steps play its key", steps(), [36])
    js("const s=document.querySelector('.instrument select');s.value='38';s.dispatchEvent(new Event('change',{bubbles:true}))")
    time.sleep(0.4)
    check("and follow when another is chosen", [steps(), js("return [...document.querySelectorAll('.instrument option')].map((o)=>o.textContent)")], [[38], ["C2 · Boom", "D2"]])
    if len(sys.argv) > 18:
        Path(sys.argv[18]).write_bytes(base64.b64decode(call("GET", f"/session/{session}/screenshot")))
    y = at_row(snare)[1]
    file_event("drop", paths=[f"{folder}/zKit.sfz"], position={"x": right, "y": y})
    time.sleep(0.5)
    check("instruments are not layered", "cannot be layered" in js("return document.querySelector('.error')?.textContent ?? ''"), True)
    js("document.querySelector('.error button').click()")
    for _ in range(3):
        click("Undo")
        time.sleep(0.2)
    check("adding one can be undone", song() == whole, True)
    # SoundFonts: a folder of instruments in one file.
    part = lambda name, data: name + struct.pack("<I", len(data)) + data
    several = lambda name, *parts: part(b"LIST", name + b"".join(parts))
    words = lambda *w: struct.pack(f"<{len(w)}H", *(x & 0xffff for x in w))
    preset = lambda name, program, bank, bag: name.ljust(20, b"\0") + words(program, bank, bag, 0, 0, 0, 0, 0, 0)
    tone = b"".join(struct.pack("<h", int(9000 * math.sin(i * math.tau / 100))) for i in range(9600)) + bytes(92)
    header = lambda name, end: name.ljust(20, b"\0") + struct.pack("<5I", 0, end, 100, 9500, 48000) + bytes([69, 0]) + words(0, 1)
    font = part(b"RIFF", b"sfbk" + several(b"sdta", part(b"smpl", tone)) + several(b"pdta",
        part(b"phdr", preset(b"Soft Keys", 0, 0, 0) + preset(b"Warm Bass", 33, 0, 1) + preset(b"Room Kit", 0, 128, 2) + preset(b"EOP", 0, 0, 3)),
        part(b"pbag", words(0, 0, 1, 0, 2, 0, 3, 0)), part(b"pmod", bytes(10)), part(b"pgen", words(41, 0, 41, 0, 41, 0, 0, 0)),
        part(b"inst", b"I".ljust(20, b"\0") + words(0) + b"EOI".ljust(20, b"\0") + words(1)), part(b"ibag", words(0, 0, 2, 0)),
        part(b"imod", bytes(10)), part(b"igen", words(54, 1, 53, 0, 0, 0)), part(b"shdr", header(b"Tone", 9600) + header(b"EOS", 0))))
    Path(folder, "zSet.sf2").write_bytes(font)
    click("Sounds")
    click("Sounds")
    time.sleep(0.5)
    entries = lambda: js("return [...document.querySelectorAll('.browser li')].map((l)=>l.querySelector('button').textContent)")
    check("a SoundFont is listed like a folder", "▸ zSet.sf2SoundFont" in entries(), True)
    js("[...document.querySelectorAll('.browser li button')].find((b)=>b.textContent.includes('zSet.sf2')).click()")
    time.sleep(0.5)
    check("and holds instruments with names", entries()[1:], ["Soft Keys", "Warm Bass", "Room Kitdrum kit"])
    file, to = spot_of("000-033"), at_row(len(was))
    mouse([go(*file), press_, go(file[0] + 30, file[1] + 30), go(*to), lift])
    time.sleep(0.6)
    bass = song()["channels"][-1]
    check("one of them can be dropped on the beat", [bass["name"], bass["instrument"]["key"], bass["instrument"]["path"].endswith("zSet.sf2/000-033")], ["Warm Bass", 60, True])
    js("[...document.querySelectorAll('.names .sound')].at(-1).click()")
    time.sleep(0.5)
    if len(sys.argv) > 25:
        Path(sys.argv[25]).write_bytes(base64.b64decode(call("GET", f"/session/{session}/screenshot")))
    check("its panel offers the others", js("return [...document.querySelector('.instrument select').options].map((o)=>o.text)"), ["Soft Keys", "Warm Bass", "Room Kit"])
    js("const s=document.querySelector('.instrument select');s.value=s.options[2].value;s.dispatchEvent(new Event('change',{bubbles:true}))")
    time.sleep(0.6)
    now = song()["channels"][-1]
    check("and changes to them", [now["id"] == bass["id"], now["instrument"]["name"], now["instrument"]["key"]], [True, "Room Kit", 36])
    check("drums have their names", js("return [...document.querySelectorAll('.instrument select')[1].options].some((o)=>o.text==='D2 · Snare')"), True)
    check("nothing went wrong", js("return document.querySelector('.error')?.textContent ?? ''"), "")
    for _ in range(2):
        click("Undo")
        time.sleep(0.2)
    check("and that can be undone", song() == whole, True)
    js("[...document.querySelectorAll('.browser li button')][0].click()")
    time.sleep(0.4)
    # The guide opens beside the editors, which still work.
    guide = lambda: js("return document.querySelector('.guide .page')?.innerText ?? ''")
    press(chr(0xE031))
    time.sleep(0.4)
    check("F1 opens the guide", "Make a boom bap beat" in guide(), True)
    version = re.search(r'^version = "(.+)"', (ROOT / "Cargo.toml").read_text(), re.M)[1]
    check("it says which version this is", js("return document.querySelector('.guide footer').textContent").split(" · ")[0], f"Headnod {version}")
    check("nothing is covered or cut off", js("const r=(s)=>document.querySelector(s).getBoundingClientRect(),g=r('.guide'),p=document.querySelector('.guide .page');const s=document.querySelector('.grid canvas');return [r('.grid canvas').left+16*s.dataset.pad+3*s.dataset.gap<=g.left+1,r('main').right<=g.left+1,r('.mixer').right<=g.left+1,g.right<=innerWidth,p.scrollWidth<=p.clientWidth,document.documentElement.scrollWidth<=innerWidth]"), [True] * 6)
    if len(sys.argv) > 26:
        Path(sys.argv[26]).write_bytes(base64.b64decode(call("GET", f"/session/{session}/screenshot")))
    x, y = at_row(0)
    count_of = lambda: len(song()["patterns"][0]["notes"].get(str(song()["channels"][0]["id"]), []))
    first = count_of()
    mouse([go(x, y), press_, lift])
    check("steps can be placed while reading", abs(count_of() - first), 1)
    click("Undo")
    type_in = lambda text: js("const i=document.querySelector('.guide input');Object.getOwnPropertyDescriptor(HTMLInputElement.prototype,'value').set.call(i,arguments[0]);i.dispatchEvent(new Event('input',{bubbles:true}))", text)
    type_in("duck kick")
    time.sleep(0.3)
    check("searching it finds the right part", guide().startswith("Let the kick through"), True)
    type_in("")
    time.sleep(0.2)
    js("const s=document.querySelector('.guide select');s.value='song';s.dispatchEvent(new Event('change',{bubbles:true}))")
    time.sleep(0.2)
    js("document.querySelector('.guide .page button').click()")
    time.sleep(0.4)
    check("a chapter opens what it is about", js("return !!document.querySelector('.song')"), True)
    click("Beat")
    press(chr(0xE031))
    time.sleep(0.3)
    check("F1 closes it again, and Sounds is back", js("return ['.guide','.browser'].map((s)=>!!document.querySelector(s))"), [False, True])
    # Plugins.
    def until(what, wanted=True):
        """Waits for something that happens on its own, up to ten seconds."""
        for _ in range(100):
            got = what()
            if got == wanted:
                break
            time.sleep(0.1)
        return got
    hosts = lambda: len(subprocess.run(["pgrep", "-f", f"{Path(BINARY).name} --host-plugin"], capture_output=True, text=True).stdout.split())
    troubles = lambda: {k: v["state"] for k, v in invoke("view")["plugins"].items()}
    words_in = lambda s: js("return document.querySelector(arguments[0])?.textContent??''", s)
    before, unplugged = hosts(), song()
    click("Plugins")
    LISTED = [["Test toneHeadnod · CLAP", "Test toneHeadnod · VST3", "Test wheelsHeadnod · VST3"], ["Test troubleHeadnod · CLAP", "Test volumeHeadnod · CLAP", "Test volumeHeadnod · VST3"]]
    check("plugins are listed by what they do", until(lambda: js("return [...document.querySelectorAll('.plugins ul')].map((u)=>[...u.querySelectorAll('li span')].map((s)=>s.textContent))"), LISTED), LISTED)
    check("a broken one is named", "Broken.clap" in words_in(".plugins .problem"), True)
    click("Add Test tone")
    tone = song()["channels"][-1]
    check("a plugin plays its own row", [tone["name"], tone["plugin"]["id"], until(troubles, {}), hosts() - before], ["Test tone", "test.tone", {}, 1])
    invoke("edit", {"command": {"type": "setNotes", "pattern": 1, "channel": tone["id"], "notes": [{"start": 0, "length": 3840, "pitch": 57, "velocity": 0.5}]}, "gesture": False})
    place = next(i for i, t in enumerate(song()["mixer"]["tracks"]) if t["id"] == tone["track"])
    def loudness():
        """The track's level from now on. The app's own meters read it too, and each reading starts over."""
        invoke("transport")
        most = 0
        for _ in range(12):
            time.sleep(0.04)
            most = max(most, invoke("transport")["tracks"][place])
        return most
    invoke("set_song", {"song": False})
    invoke("play")
    time.sleep(0.5)
    loud = loudness()
    check("it can be heard", loud > 0.1, True)
    check("and is selected", words_in(".instrument strong"), "Test tone")
    click("Add Test volume to Test tone")
    check("effects go to the sound being worked on", [e["plugin"]["name"] for e in song()["mixer"]["tracks"][place]["effects"]], ["Test volume"])
    until(troubles, {})
    js("[...document.querySelectorAll('.unit .pluginButton button')].find((b)=>b.textContent==='Settings').click()")
    check("its settings open", until(lambda: words_in(".plugged .knobs"), "OtherLevel"), "OtherLevel")
    x, y = js("const r=document.querySelector('.plugged .knob[aria-label=Level]').getBoundingClientRect();return [r.x+r.width/2,r.y+r.height/2]")
    mouse([go(x, y), press_, go(x, y + 60), go(x, y + 170), lift])
    check("a knob changes what is heard", [list(song()["mixer"]["tracks"][place]["effects"][0]["plugin"]["values"].values()), until(lambda: loudness() < 0.001)], [[0], True])
    check("the plugin's own words show", until(lambda: "0%" in js("return document.querySelector('.plugged .knob[aria-label=Level]').title")), True)
    if len(sys.argv) > 27:
        Path(sys.argv[27]).write_bytes(base64.b64decode(call("GET", f"/session/{session}/screenshot")))
    check("the settings cover nothing else", js("const p=document.querySelector('.plugged').getBoundingClientRect(),m=document.querySelector('main').getBoundingClientRect();return [p.left>=m.left,p.right<=m.right+1,p.bottom<=m.bottom+1]"), [True] * 3)
    click("Undo")
    check("undo is heard as well", until(lambda: abs(loudness() - loud) < 0.02), True)
    # The window of this plugin turns the level to a quarter a while after it opens.
    volume = lambda: song()["mixer"]["tracks"][place]["effects"][0]["plugin"]
    check("only a plugin with a window offers it", js("return [document.querySelectorAll('.instrument button').length,[...document.querySelectorAll('.unit .pluginButton button')].map((b)=>b.textContent)]"), [1, ["Open window", "Close settings"]])
    click("Open window")
    check("a change in its window reaches the project", [until(lambda: bool(volume().get("state"))), until(lambda: abs(loudness() - loud / 4) < 0.02)], [True, True])
    check("and its knob", until(lambda: "25%" in js("return document.querySelector('.plugged .knob[aria-label=Level]').title")), True)
    changed = song()
    click("Undo")
    check("undo changes the plugin back", ["state" in volume(), until(lambda: abs(loudness() - loud) < 0.02), until(lambda: "100%" in js("return document.querySelector('.plugged .knob[aria-label=Level]').title"))], [False, True, True])
    click("Redo")
    check("redo as well", [song() == changed, until(lambda: abs(loudness() - loud / 4) < 0.02)], [True, True])
    click("Undo")
    until(lambda: abs(loudness() - loud) < 0.02)
    js("document.querySelector('.plugged .knob[aria-label=Level]').dispatchEvent(new MouseEvent('contextmenu',{bubbles:true,cancelable:true,clientX:400,clientY:300}))")
    time.sleep(0.3)
    click("Automate Test tone level")
    check("its settings can be automated", song()["song"]["clips"][-1]["automation"]["target"]["type"], "plugin")
    click("Undo")
    click("Beat")
    invoke("play")
    press("\ue00c")
    check("Escape closes the settings", js("return !!document.querySelector('.plugged')"), False)
    js("[...document.querySelectorAll('.plugins li')].find((l)=>l.textContent.includes('Test volume')&&l.textContent.includes('VST3')).querySelector('.add').click()")
    chain = lambda: song()["mixer"]["tracks"][place]["effects"]
    until(lambda: len(chain()), 2)
    until(troubles, {})
    other = lambda: chain()[-1]["plugin"]
    check("a VST3 plugin works next to CLAP ones", [other()["id"][:5], troubles()], ["vst3:", {}])
    js("[...document.querySelectorAll('.unit .pluginButton button')].findLast((b)=>b.textContent==='Open window').click()")
    check("and a change in its window arrives too", until(lambda: bool(other().get("state"))), True)
    js("[...document.querySelectorAll('.unit .pluginButton button')].findLast((b)=>b.textContent.includes('ettings')).click()")
    check("with its words and steps", [until(lambda: "25 %" in js("return document.querySelector('.plugged .knob[aria-label=Level]')?.title??''")), js("return !!document.querySelector('.plugged select')")], [True, True])
    press("\ue00c")
    for _ in range(4):
        if len(chain()) > 1:
            click("Undo")
    check("and undo takes it away", [len(chain()), until(troubles, {})], [1, {}])
    click("Add Test trouble to Test tone")
    trouble = song()["mixer"]["tracks"][place]["effects"][-1]["id"]
    until(troubles, {})
    js("[...document.querySelectorAll('.unit .pluginButton button')].at(-1).click()")
    until(lambda: js("return !!document.querySelector('.plugged select')"))
    js("const s=document.querySelector('.plugged select');s.value='1';s.dispatchEvent(new Event('change',{bubbles:true}))")
    check("a crash is told", until(lambda: "Test trouble" in words_in(".error")), True)
    check("only that plugin stops", [troubles(), until(lambda: abs(loudness() - loud) < 0.02), invoke("transport")["playing"]], [{str(trouble): "failed"}, True, True])
    click("Undo")
    click("Open again")
    check("it can be opened again", [until(troubles, {}), js("return document.querySelectorAll('.error').length")], [{}, 0])
    # Fault 5 makes it ten milliseconds late.
    js("const s=document.querySelector('.plugged select');s.value='5';s.dispatchEvent(new Event('change',{bubbles:true}))")
    check("a late plugin says what it adds", until(lambda: "Adds 10.0 ms" in words_in(".plugged header")), True)
    check("and the rest plays on with it", [until(lambda: abs(loudness() - loud) < 0.02), troubles()], [True, {}])
    click("Undo")
    invoke("stop")
    check("each plugin has its own process", hosts() - before, 3)
    js("document.querySelector('[aria-label=\"Remove Test tone\"]').click()")
    check("they end when they are not needed", until(lambda: hosts() - before, 0), 0)
    for _ in range(12):
        if song() == unplugged:
            break
        click("Undo")
    check("all of it can be undone", [song() == unplugged, until(lambda: hosts() - before, 0)], [True, 0])
    click("Library")

    # The Sound Library. This downloads 9 MB from GitHub, and the start of something bigger.
    packs = lambda: {p["id"]: p for p in invoke("library")}
    row = lambda pack, script: js(f"const r=document.querySelector(`[data-pack=\"{pack}\"]`);{script}")
    def wait_for(done, seconds=60):
        end = time.time() + seconds
        while not done() and time.time() < end:
            time.sleep(0.2)
        return done()
    js("[...document.querySelectorAll('.browser [role=tab]')][0].click()")
    time.sleep(0.4)
    check("the panel's buttons fit", js("const h=document.querySelector('.browser header');return h.scrollWidth<=h.clientWidth"), True)
    check("a library with nothing installed has the built-in sounds", js("return [...document.querySelectorAll('.browser li')].map((l)=>l.textContent)"), ["▸ Built-in sounds"])
    js("document.querySelector('.browser li button').click()")
    time.sleep(0.4)
    if len(sys.argv) > 21:
        Path(sys.argv[21]).write_bytes(base64.b64decode(call("GET", f"/session/{session}/screenshot")))
    js("document.querySelector('.browser [aria-label=\"Add Low tom\"]').click()")
    time.sleep(0.5)
    check("a built-in sound can be added", song()["channels"][-1]["name"], "Low tom")
    invoke("undo")
    js("document.querySelector('.browser header>button').click()")
    time.sleep(0.5)
    check("the library lists instruments with their size and licence", [js("return document.querySelectorAll('.library li').length") > 10, "9 MB to download" in row("flute", "return r.textContent"), "CC BY 4.0" in row("flute", "return r.textContent")], [True, True, True])
    js("[...document.querySelectorAll('.library .chips button')].find((b)=>b.textContent==='Wind').click()")
    time.sleep(0.2)
    check("they can be narrowed down by kind", js("return [...document.querySelectorAll('.library li b')].map((b)=>b.textContent)"), ["Solo saxophones", "Bear Sax", "Ixox Flute", "Ocarina"])
    row("saxophones", "r.querySelector('button').click()")
    wait_for(lambda: (packs()["saxophones"]["received"] or 0) > 0, 20)
    if len(sys.argv) > 19:
        time.sleep(0.5)
        Path(sys.argv[19]).write_bytes(base64.b64decode(call("GET", f"/session/{session}/screenshot")))
    row("saxophones", "r.querySelector('button').click()")
    stopped = wait_for(lambda: packs()["saxophones"]["received"] is None, 5)
    check("a download can be cancelled", [stopped, packs()["saxophones"]["installed"], packs()["saxophones"]["error"], [f for f in os.listdir(f"{data}/library") if not f.startswith(".lock")]], [True, False, None, []])
    # As if a project from another computer had been opened.
    edit(type="addInstrument", instrument={"path": "library:/flute/Ixox Flute.sfz", "name": "Flute", "key": 60})
    before = invoke("view")["missing"]
    row("flute", "r.querySelector('button').click()")
    check("a pack can be installed", [wait_for(lambda: packs()["flute"]["installed"]), packs()["flute"]["error"]], [True, None])
    check("a project that was missing it can play again", [before, wait_for(lambda: invoke("view")["missing"] == [], 5), invoke("preview_channel", {"channel": song()["channels"][-1]["id"], "pitch": 60})], [["Flute"], True, None])
    invoke("undo")
    wait_for(lambda: row("flute", "return r.textContent.includes('Show')"), 3)
    row("flute", "r.querySelector('button.on').click()")
    time.sleep(0.6)
    check("Show lists its instruments by name", js("return [document.querySelectorAll('dialog').length,...[...document.querySelectorAll('.browser [data-file]')].map((b)=>b.textContent)]"), [0, "Flute"])
    js("document.querySelector('.browser [aria-label=\"Add Flute\"]').click()")
    time.sleep(1)
    flute = song()["channels"][-1]
    check("projects do not depend on where the library is", [flute["name"], flute["instrument"]["path"]], ["Flute", "library:/flute/Ixox Flute.sfz"])
    if len(sys.argv) > 20:
        Path(sys.argv[20]).write_bytes(base64.b64decode(call("GET", f"/session/{session}/screenshot")))
    js("document.querySelector('.browser header>button').click()")
    time.sleep(0.4)
    row("flute", "r.querySelector('button').click()")
    time.sleep(0.2)
    check("removing one in use says so", [packs()["flute"]["installed"], "This project plays it" in row("flute", "return r.textContent")], [True, True])
    row("flute", "r.querySelector('button').click()")
    check("it is removed on the second press", [wait_for(lambda: not packs()["flute"]["installed"], 5), os.path.exists(f"{data}/library/flute")], [True, False])
    js("[...document.querySelectorAll('.library .chips button')].at(-1).click()")
    time.sleep(0.3)
    with zipfile.ZipFile(f"{folder}/Dusty Kit.zip", "w") as z:
        z.write(f"{folder}/clicks.wav", "Dusty/Samples/hit.wav")
        z.writestr("Dusty/Dusty.sfz", "<region> sample=Samples/hit.wav key=60")
        z.writestr("Dusty/setup.sh", "bad")
    check("your own archive can be added", invoke("add_own", {"path": f"{folder}/Dusty Kit.zip"}), "Dusty Kit")
    check("only the sounds in it are kept", sorted(str(p.relative_to(f"{data}/library/own")) for p in Path(f"{data}/library/own").rglob("*") if p.is_file()), ["Dusty Kit/Dusty.sfz", "Dusty Kit/Samples/hit.wav"])
    js("const i=document.querySelector('.library input');Object.getOwnPropertyDescriptor(HTMLInputElement.prototype,'value').set.call(i,'https://github.com/freepats/ukulele1');i.dispatchEvent(new Event('input',{bubbles:true}))")
    click("Add link")
    check("so can a page on GitHub", wait_for(lambda: js("return [!!document.querySelector('dialog'),...[...document.querySelectorAll('.browser [data-file]')].map((b)=>b.dataset.file.split(' ')[0])]") == [False, "Ukulele"]), True)
    js("document.querySelector('.browser header>button').click()")
    time.sleep(0.4)
    js("[...document.querySelectorAll('.library .chips button')].at(-1).click()")
    wait_for(lambda: js("return document.querySelectorAll('[data-own]').length") == 2, 5)
    check("both are listed", js("return [...document.querySelectorAll('[data-own] b')].map((b)=>b.textContent)"), ["Dusty Kit", "ukulele1"])
    if len(sys.argv) > 28:
        Path(sys.argv[28]).write_bytes(base64.b64decode(call("GET", f"/session/{session}/screenshot")))
    click("Show Dusty Kit")
    time.sleep(0.6)
    js("document.querySelector('.browser [aria-label=\"Add Dusty.sfz\"]').click()")
    check("it plays from the library", [wait_for(lambda: "Dusty" in str(song()["channels"][-1].get("instrument")), 5), (song()["channels"][-1].get("instrument") or {}).get("path")], [True, "library:/own/Dusty Kit/Dusty.sfz"])
    js("[...document.querySelectorAll('.browser li button')].find((b)=>b.textContent.includes('Samples')).click()")
    time.sleep(0.4)
    js("document.querySelector('.browser [aria-label=\"Add hit.wav\"]').click()")
    check("and so do plain sounds in it", wait_for(lambda: "hit" in str(song()["channels"][-1].get("sample")), 5), True)
    invoke("undo")
    invoke("undo")
    for name in ["Dusty Kit", "ukulele1"]:
        invoke("remove_own", {"name": name})
    check("they can be removed", invoke("own_sounds")["own"], [])
    invoke("undo")
    check("adding from the library can be undone", song() == whole, True)
    js("[...document.querySelectorAll('.browser [role=tab]')][1].click()")
    time.sleep(0.4)
    check("Folders goes back to the last folder", js("return document.querySelectorAll('.browser [data-file=\"zKit.sfz\"]').length"), 1)
    # Sound settings. A second virtual output stands in for a pair of headphones.
    other = f"other{os.getpid()}"
    extra.append(subprocess.run(["pactl", "load-module", "module-null-sink", f"sink_name={other}"], capture_output=True, text=True, check=True).stdout.strip())
    time.sleep(0.7)
    def playing_to():
        """The test outputs that the app is connected to."""
        found, port = set(), ""
        for line in subprocess.run(["pw-link", "-l"], capture_output=True, text=True).stdout.splitlines():
            if not line.startswith(" "):
                port = line
            elif "alsa_playback.headnod:" in line and port.split(":")[0] in (sink, other):
                found.add(port.split(":")[0])
        return found
    invoke("set_input", {"id": f"pulseaudio:{voice}"})
    invoke("set_side", {"side": "left"})
    invoke("set_metronome", {"on": True})
    invoke("set_loop", {"range": [3840, 7680]})
    invoke("set_song", {"song": True})
    click("Project menu")
    click("Sound settings")
    time.sleep(1)
    check("sound starts at the output from the settings file", playing_to(), {sink})
    js(pick, '[aria-label="Sound output"]', other)
    time.sleep(2)
    check("sound moves to the chosen output", playing_to(), {other})
    js(pick, '[aria-label="Buffer size"]', "128")
    time.sleep(2)
    now = invoke("view")
    check("the rest carries over", [now["sound"], now["input"], now["hear"], now["metronome"], now["cycle"], now["audioError"]],
          [{"output": f"pipewire:{other}", "buffer": 128}, f"pulseaudio:{voice}", None, True, [3840, 7680], None])
    if len(sys.argv) > 14:
        Path(sys.argv[14]).write_bytes(base64.b64decode(call("GET", f"/session/{session}/screenshot")))
    click("Play to test")
    time.sleep(1.5)
    moving = invoke("transport")
    check("it plays in the loop with the new settings", [moving["playing"], 3840 <= moving["position"] < 7680, moving["dropouts"]], [True, True, 0])
    invoke("stop")
    wrong = invoke("set_sound", {"output": "pipewire:nothing", "buffer": 128})
    check("an output that is gone changes nothing", ["nothing was changed" in str(wrong), invoke("view")["sound"]["output"], playing_to()], [True, f"pipewire:{other}", {other}])
    check("settings are remembered", json.loads(Path(data, "sound.json").read_text()), {"output": f"pipewire:{other}", "buffer": 128})
    invoke("set_sound", {"output": f"pipewire:{sink}", "buffer": 256})
    check("and can be changed back", playing_to(), {sink})
    invoke("set_input", {"id": None})
    click("Done")
    # Older web views draw upright controls wrongly, so this checks where things are and not only that they work.
    level = lambda: song()["mixer"]["master_gain"]
    before = level()
    for part in (0.25, 0.75):
        x, y, w, h = js("const r=document.querySelector('.master .fader').getBoundingClientRect();return [r.x,r.y,r.width,r.height]")
        call("POST", f"/session/{session}/actions", {"actions": [{"type": "pointer", "id": "mouse", "parameters": {"pointerType": "mouse"}, "actions": [
            {"type": "pointerMove", "duration": 40, "x": int(x + w / 2), "y": round(y + h * (1 - part))}, {"type": "pointerDown", "button": 0}, {"type": "pointerUp", "button": 0}]}]})
        time.sleep(0.4)
        check(f"clicking {part:.0%} of the way up the fader sets that level", [w < h, abs(level() / 1.5 - part) < 0.06], [True, True])
    edit(type="setMasterGain", gain=before)
    check("the shared button's label fits inside it", js("const b=document.querySelector('.addShared').getBoundingClientRect(),s=document.querySelector('.addShared span').getBoundingClientRect();return s.left>=b.left&&s.right<=b.right&&s.height>s.width"), True)
    eq = lambda: song()["mixer"]["effects"][-1]
    values = lambda *names: [round(eq()["values"][n], 1) for n in names]
    pick = lambda label, text: (js("""const s=document.querySelector(`.eq select[aria-label="${arguments[0]}"]`);s.value=[...s.options].find(o=>o.text===arguments[1]).value;
       s.dispatchEvent(new Event('change',{bubbles:true}))""", label, text), time.sleep(0.4))
    click("Master effects")
    click("Add effect")
    js("[...document.querySelectorAll('.rack [role=menuitem]')].find(b=>b.textContent==='EQ').click()")
    time.sleep(0.4)
    js("[...document.querySelectorAll('.eqButton')].at(-1).click()")
    time.sleep(0.6)
    middle = lambda s: js("const r=document.querySelector(arguments[0]).getBoundingClientRect();return [r.x+r.width/2,r.y+r.height/2]", s)
    gx, gy, gw, gh = js("const r=document.querySelector('.eq .graph').getBoundingClientRect();return [r.x,r.y,r.width,r.height]")
    at = lambda hz, db: go(gx + gw * math.log(hz / 20) / math.log(1000), gy + gh * (0.5 - db / 52))
    check("a new EQ shows its three bands", js("return document.querySelectorAll('.eq .handle').length"), 3)
    mouse([go(*middle(".eq .handle[aria-label^='Band 2']")), press_, at(400, -10), lift])
    f, g = values("freq2", "gain2")
    check("dragging a band sets its frequency and gain", [abs(f - 400) < 8, abs(g + 10) < 0.4], [True, True])
    click("Undo")
    check("a drag undoes in one step", values("freq2", "gain2"), [800, 0])
    mouse([at(2000, 8), press_, lift, press_, lift])
    f, g = values("freq4", "gain4")
    check("double-clicking the graph adds a band", [eq()["values"]["on4"], abs(f - 2000) < 40, abs(g - 8) < 0.4], [1, True, True])
    js("document.querySelector(\".eq .handle[aria-label^='Band 4']\").dispatchEvent(new WheelEvent('wheel',{deltaY:-100,bubbles:true,cancelable:true}))")
    time.sleep(0.3)
    check("scrolling makes it narrower", eq()["values"]["q4"] > 0.95, True)
    mouse([go(*middle(".eq .bands button:nth-child(1)")), press_, lift])
    pick("Band type", "Low cut")
    pick("Slope", "48 dB")
    check("a band's numbers can be read", js("const t=document.querySelector('.eq footer').textContent;return ['100 Hz','Q 0.71'].every(x=>t.includes(x))"), True)
    check("a band can be a steep low cut", [eq()["values"]["type1"], eq()["values"]["slope1"]], [3, 4])
    fits = lambda: js("const e=document.querySelector('.eq').getBoundingClientRect();return [...document.querySelectorAll('.eq header>*,.eq footer>*')].every(x=>{const r=x.getBoundingClientRect();return r.left>=e.left&&r.right<=e.right&&r.bottom<=e.bottom})&&document.querySelector('.eq .graph').clientHeight>=120")
    check("everything in the EQ fits", fits(), True)
    pick("Compare with", song()["mixer"]["tracks"][0]["name"])
    invoke("play")
    time.sleep(1.5)
    lit = "const c=document.querySelector('.eq canvas'),d=c.getContext('2d').getImageData(0,0,c.width,c.height).data;let n=0;for(let i=3;i<d.length;i+=4)n+=d[i]>0;return n/(d.length/4)"
    check("the sound shows behind the curve", js(lit) > 0.15, True)
    if len(sys.argv) > 22:
        Path(sys.argv[22]).write_bytes(base64.b64decode(call("GET", f"/session/{session}/screenshot")))
    mouse([go(*middle(".eq .listen")), press_])
    check("a band can be held to hear it alone", js("return document.querySelector('.eq .listen').ariaPressed"), "true")
    mouse([lift])
    check("and stops when let go", js("return document.querySelector('.eq .listen').ariaPressed"), "false")
    check("playing with the EQ open drops nothing", invoke("transport")["dropouts"], 0)
    invoke("stop")
    click("Starting points")
    js("[...document.querySelectorAll('.eq [role=menuitem]')].find(b=>b.textContent==='Dusty sample').click()")
    time.sleep(0.4)
    check("a starting point replaces the bands", [[eq()["values"][f"on{n}"] for n in range(1, 9)], eq()["values"]["type3"]], [[1, 1, 1, 0, 0, 0, 0, 0], 4])
    x, y = middle(".eq .handle[aria-label^='Band 2']")
    mouse([go(x, y), press_, lift, press_, lift])
    check("double-clicking a band removes it", eq()["values"]["on2"], 0)
    press("\ue00c")
    check("Escape closes the EQ", js("return document.querySelectorAll('.eq').length"), 0)
    check("no error is shown at the end", js("return [...document.querySelectorAll('.error')].map((e)=>e.textContent)"), [])
finally:
    if session:
        try:
            call("DELETE", f"/session/{session}")
        except Exception as e:
            print("could not close the session:", e)
    driver.terminate()
    for p in players:
        p.kill()
        p.wait()
    subprocess.run(["pactl", "unload-module", module])
    for m in [voice_module, *extra]:
        subprocess.run(["pactl", "unload-module", m])
    time.sleep(1)
    left = subprocess.run(["pgrep", "-f", f"{Path(BINARY).name} --host-plugin"], capture_output=True, text=True).stdout.split()
    print("ok   no plugin is left running" if not left else f"FAIL plugins are left running: {left}")
    check.failed |= bool(left)
    if folder:
        shutil.rmtree(folder)
    shutil.rmtree(data, ignore_errors=True)
sys.exit(check.failed)
