"""Drives the real app through WebKitWebDriver: painting, velocity, undo, playback, patterns.

Usage: python3 -I app/e2e/smoke.py [screenshot.png]   (build the app first; plays silently)
"""
import base64, json, os, subprocess, sys, time, urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
PORT = 4455
driver = subprocess.Popen(["WebKitWebDriver", f"--port={PORT}"], env={**os.environ, "TAURI_AUTOMATION": "true", "TAURI_WEBVIEW_AUTOMATION": "true"})
session = None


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
    js("[...document.querySelectorAll('button')].find(b=>b.textContent.includes(arguments[0])).click()", label)
    time.sleep(0.3)


def drag(points):
    """Presses at the first (step, row) pad, passes through the rest, releases. Offsets are in pixels."""
    box = js("const r=document.querySelector('.grid canvas').getBoundingClientRect();return [r.x,r.y]")
    at = lambda p: {"type": "pointerMove", "duration": 40, "x": int(box[0] + p[0] * 30 + p[0] // 4 * 10 + 15), "y": int(box[1] + p[1] * 42 + 21 + (p[2] if len(p) > 2 else 0))}
    moves = [at(points[0]), {"type": "pointerDown", "button": 0}, *map(at, points[1:]), {"type": "pointerUp", "button": 0}]
    call("POST", f"/session/{session}/actions", {"actions": [{"type": "pointer", "id": "mouse", "parameters": {"pointerType": "mouse"}, "actions": moves}]})
    time.sleep(0.3)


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
    invoke("edit", {"command": {"type": "setMasterGain", "gain": 0}, "gesture": False})

    drag([(0, 0)])
    check("clicking a pad adds a step", notes(0), {0: 0.8})
    drag([(4, 1), (5, 1), (6, 1), (7, 1)])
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

    click("Duplicate")
    v = invoke("view")
    check("duplicate makes a second pattern", len(v["project"]["patterns"]), 2)
    check("unsaved work is flagged", v["dirty"], True)
    check("no error is shown", js("return document.querySelectorAll('.error').length"), 0)
    if len(sys.argv) > 1:
        Path(sys.argv[1]).write_bytes(base64.b64decode(call("GET", f"/session/{session}/screenshot")))
finally:
    if session:
        try:
            call("DELETE", f"/session/{session}")
        except Exception as e:
            print("could not close the session:", e)
    driver.terminate()
sys.exit(check.failed)
