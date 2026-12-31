"""Drives the real app through WebKitWebDriver: painting, velocity, undo, playback, patterns.

Usage: python3 -I app/e2e/smoke.py [steps.png] [roll.png] [synth.png] [song.png] [audio.png] [effects.png]   (build the app first; plays silently)
"""
import base64, json, math, os, struct, subprocess, shutil, sys, tempfile, time, urllib.request, wave
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
PORT = 4455
driver = subprocess.Popen(["WebKitWebDriver", f"--port={PORT}"], env={**os.environ, "TAURI_AUTOMATION": "true", "TAURI_WEBVIEW_AUTOMATION": "true"})
session = None
folder = None


def call(method, path, body=None):
    data = None if body is None else json.dumps(body).encode()
    r = urllib.request.Request(f"http://127.0.0.1:{PORT}{path}", data, {"Content-Type": "application/json"}, method=method)
    try:
        return json.load(urllib.request.urlopen(r, timeout=20))["value"]
    except urllib.error.HTTPError as e:
        raise RuntimeError(e.read().decode()) from None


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
    session = call("POST", "/session", {"capabilities": {"alwaysMatch": {"webkitgtk:browserOptions": {"binary": str(ROOT / "target/release/openstudio"), "args": []}}}})["sessionId"]
    time.sleep(2)
    # The panel layout is stored with the user's own settings, so put it back afterwards.
    layout = js("return [localStorage.getItem('panels'),localStorage.getItem('folder')]")
    invoke("edit", {"command": {"type": "setMasterGain", "gain": 0}, "gesture": False})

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

    click("Pattern actions")
    click("Duplicate")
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
    js("localStorage.setItem('folder',arguments[0])", folder)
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
    check("audio plays", any(x > 0 for x in invoke("transport")["tracks"]), True)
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
    check("no error is shown", js("return document.querySelectorAll('.error').length"), 0)
    if len(sys.argv) > 1:
        Path(sys.argv[1]).write_bytes(base64.b64decode(call("GET", f"/session/{session}/screenshot")))
finally:
    if session:
        try:
            js("['panels','folder'].forEach((k,i)=>arguments[0][i]===null?localStorage.removeItem(k):localStorage.setItem(k,arguments[0][i]))", layout)
            time.sleep(1)
        except Exception as e:
            print("could not restore the panel layout:", e)
        try:
            call("DELETE", f"/session/{session}")
        except Exception as e:
            print("could not close the session:", e)
    driver.terminate()
    if folder:
        shutil.rmtree(folder)
sys.exit(check.failed)
