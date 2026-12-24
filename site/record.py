#!/usr/bin/env python3
"""Records the landing page's demo by typing into a real orbit in a pty.
Writes site/demo.mp4, site/demo.png (poster) and site/demo.vtt (captions).
Needs agg and ffmpeg (brew install agg ffmpeg), and basedpyright on PATH
(pip install basedpyright) for the language server scene.
Run: python3 site/record.py [path/to/orbit] [--font-dir DIR_WITH_IBM_PLEX_MONO]"""
import argparse, codecs, fcntl, json, os, pathlib, pty, re, select, shutil, struct
import subprocess, sys, termios, time

COLS, ROWS = 92, 22
site = pathlib.Path(__file__).resolve().parent
ap = argparse.ArgumentParser()
ap.add_argument("orbit", nargs="?", default=shutil.which("orbit"))
ap.add_argument("--font-dir")
args = ap.parse_args()

tmp = pathlib.Path("/tmp/badges")  # short: the status line shows it
tmp.mkdir()  # stops here if it already exists
demo = tmp / "demo"
demo.mkdir()
(demo / "notes.md").write_text("# thursday\n\nls *.py\n")
(demo / "shapes.py").write_text('''\
"""Shapes for the badge printer."""


class Box:
    def __init__(self, width, height):
        self.width = width
        self.height = height

    def area(self):
        return self.width * self.height

    def scale(self, by):
        return Box(self.width * by, self.height * by)

    def half(self):
        return self
''')
(demo / "colors.py").write_text('INK = "#1c2233"\n')
(demo / "old.py").write_text("")
(demo / "sizes.md").write_text("""\
# badge sizes

```py
from shapes import Box
badge = Box(3, 4)
print(badge.area(), badge.half().area())
```
""")
config = tmp / "config/orbit"
config.mkdir(parents=True)
(config / "init.lua").write_text(
    'orbit.option.set("theme", "gruvbox")\n'
    # only real errors: the demo code has no type annotations
    'orbit.lsp.languages.python.servers = { { name = "basedpyright",'
    ' cmd = { "basedpyright-langserver", "--stdio" },'
    ' settings = { basedpyright = { analysis = { typeCheckingMode = "basic" } } } } }\n'
)
server = shutil.which("basedpyright-langserver")
assert server, "basedpyright-langserver is not on PATH"
# HOME is the temp folder: nothing of yours can show up in the video
env = {
    "PATH": f"{os.path.dirname(os.path.realpath(sys.executable))}:{os.path.dirname(server)}:/usr/bin:/bin",
    "PYTHONDONTWRITEBYTECODE": "1", "HOME": str(tmp), "SHELL": "/bin/sh", "LANG": "en_US.UTF-8",
    "TERM": "xterm-256color", "COLORTERM": "truecolor", "XDG_CONFIG_HOME": str(tmp / "config"),
}

git_env = {**env, "GIT_AUTHOR_NAME": "Ada", "GIT_AUTHOR_EMAIL": "ada@example.com",
           "GIT_COMMITTER_NAME": "Ada", "GIT_COMMITTER_EMAIL": "ada@example.com",
           "GIT_AUTHOR_DATE": "2026-12-14T12:00:00Z", "GIT_COMMITTER_DATE": "2026-12-14T12:00:00Z"}
for cmd in (["init", "-qb", "main"], ["add", "."], ["commit", "-qm", "Boxes for the badge printer"]):
    subprocess.run(["git", *cmd], cwd=demo, env=git_env, check=True)

pid, fd = pty.fork()
if pid == 0:
    os.chdir(demo)
    os.execve(args.orbit, [args.orbit, "notes.md"], env)
fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", ROWS, COLS, 0, 0))

start = time.time()
events, cues, presses = [], [], []
decode = codecs.getincrementaldecoder("utf-8")("replace").decode


def wait(seconds):
    end = time.time() + seconds
    while (left := end - time.time()) > 0:
        if select.select([fd], [], [], left)[0]:
            try:
                data = os.read(fd, 65536)
            except OSError:
                return
            events.append([time.time() - start, "o", decode(data)])


def keys(text, gap=0.09):
    for i, ch in enumerate(text):
        presses.append((time.time() - start, ch, i > 0))
        os.write(fd, ch.encode())
        wait(gap)


def key(seq, after=0.7):
    presses.append((time.time() - start, NAMES.get(seq, seq), False))
    os.write(fd, seq.encode())
    wait(after)


def cue(text):
    cues.append((time.time() - start, text))


ESC, RET, TAB, ALT_RUN, DOWN = "\x1b", "\r", "\t", "\x1b!", "\x1b[B"
NAMES = {ESC: "esc", RET: "enter", TAB: "tab", ALT_RUN: "alt-!", DOWN: "down", " ": "space"}

wait(1.0)
first = time.time() - start  # the video starts here, with the file drawn

cue("alt-! runs the line. Its output is text in the file.")
wait(0.8)
key("j", 0.3); key("j", 0.9)
key(ALT_RUN, 1.8)

cue("| pipes the selection through a command.")
key("j", 0.3); key("x", 0.3); key("x", 0.3); key("x", 0.9)
key("|", 0.5); keys("sort -r"); wait(0.5); key(RET, 1.8)

cue("space f finds a file.")
key(" ", 0.3); key("f", 0.7); keys("shap", 0.14); wait(0.5); key(RET, 1.2)

cue("% s selects every match. One edit changes them all.")
key("%", 0.7); key("s", 0.5); keys("width", 0.12); wait(0.7); key(RET, 1.2)
key("c", 0.5); keys("across", 0.13); wait(0.5); key(ESC, 1.1)
key(",", 0.3); keys(":w"); key(RET, 1.3)

cue("Git marks the lines you changed. ] g jumps to the next one.")
key("g", 0.1); key("g", 0.7)
for _ in range(3):
    key("]", 0.15); key("g", 0.75)

cue("space g r puts a change back. The language server flags what that breaks.")
key(" ", 0.25); key("g", 0.25); key("r", 2.6)
key("u", 1.4)

cue("space g b shows who last changed a line.")
key("k", 0.4); key(" ", 0.25); key("g", 0.25); key("b", 2.0)

cue("Completion comes from the language server. Tab takes it.")
key("g", 0.1); key("e", 0.5); key("A", 0.5); keys(".sc", 0.25); wait(1.4)
key(TAB, 0.6); keys("(0.5)", 0.12); wait(0.3); key(ESC, 0.6)

cue("K shows what a name is.")
key("F", 0.2); key("s", 0.5); key("K", 2.4); key(ESC, 0.4)
keys(":w"); key(RET, 1.0)

cue("space w v splits the window. Each side has its own file.")
key(" ", 0.25); key("w", 0.25); key("v", 1.2)
key(" ", 0.3); key("f", 0.6); keys("siz", 0.14); wait(0.5); key(RET, 1.2)

cue("space r runs the code block, using the file you just edited.")
key("j", 0.2); key("j", 0.2); key("j", 0.6)
key(" ", 0.3); key("r", 2.4)

cue("space w s splits again, and - opens the folder as text.")
key(" ", 0.25); key("w", 0.25); key("s", 1.1)
key("-", 1.3)

cue("Edit a name, and :w renames the file.")
key("g", 0.1); key("g", 0.4); key("j", 0.5)  # past .git/
key("e", 0.5); key("c", 0.4); keys("palette", 0.12); wait(0.4); key(ESC, 0.6)
keys(":w"); key(RET, 1.8)

cue("space w w moves between windows.")
key(" ", 0.25); key("w", 0.25); key("w", 1.2)

cue("space t previews the themes.")
key(" ", 0.4); key("t", 0.9)
for _ in range(5):
    key(DOWN, 0.9)
key(ESC, 1.4)
end = time.time() - start
os.kill(pid, 9)


def key_overlay():
    """The keys being pressed, as a one-row terminal recording: a label at the
    right, on black, which ffmpeg makes transparent."""
    clear = "\x1b[?25l\x1b[H\x1b[48;2;0;0;0m" + " " * COLS
    out, tokens, last = [[0, "o", clear]], [], None
    for t, name, joins in presses:
        if last is not None and t - last > 1.0:  # a pause: the label goes, a new one starts
            out.append([last + 1.0, "o", clear])
            tokens = []
        if joins and tokens:
            tokens[-1] += name
        else:
            tokens.append(name)
        label = f"  {'  '.join(tokens[-5:])}  "
        out.append([t, "o", f"{clear}\x1b[1;{COLS - len(label)}H"
                            f"\x1b[48;2;80;73;69m\x1b[38;2;235;219;178m{label}"])
        last = t
    out.append([last + 1.0, "o", clear])
    return out


def render(name, rows, evs):
    """Events to a gif. Times are trimmed so that everything drawn before `first` is there at 0."""
    cast, gif = tmp / f"{name}.cast", tmp / f"{name}.gif"
    # agg reads an underline colour (SGR 58) as other attributes, and draws white blocks: drop
    # it. A sequence cut in two by a read waits for its other half.
    clean, held = [], ""
    for t, kind, data in evs:
        data = held + data
        held = m[0] if (m := re.search(r"\x1b(\[[\d;:?]*)?$", data)) else ""
        data = data[:len(data) - len(held)]
        data = re.sub(r"\x1b\[58[;:][\d;:]*m", "", data)
        clean.append([t, kind, re.sub(r"\x1b\[4:[1-5]m", "\x1b[4m", data)])
    with cast.open("w") as f:
        f.write(json.dumps({"version": 2, "width": COLS, "height": rows}) + "\n")
        for t, kind, data in clean:
            f.write(json.dumps([max(0.0, t - first), kind, data]) + "\n")
        f.write(json.dumps([end - first, "o", ""]) + "\n")
    font = ["--font-dir", args.font_dir] if args.font_dir else []
    subprocess.run(["agg", "--quiet", *font, "--text-font-family", "IBM Plex Mono,Menlo",
                    "--font-size", "28", "--line-height", "1.45", "--fps-cap", "30",
                    "--idle-time-limit", "60", "--last-frame-duration", "1", str(cast), str(gif)],
                   check=True)
    return str(gif)


def crop(rows):
    # agg pads by one column and half a row on each side, in its own colour: cut that off
    return f"fps=30,crop=trunc(iw*{COLS}/{COLS + 2}/2)*2:trunc(ih*{rows}/{rows + 1}/2)*2"


ff = ["ffmpeg", "-y", "-loglevel", "error"]
subprocess.run([*ff, "-i", render("demo", ROWS, events), "-i", render("keys", 1, key_overlay()),
                "-filter_complex",
                f"[0]{crop(ROWS)}[v];"
                f"[1]{crop(1)},format=rgba,colorkey=0x000000:0.1,colorchannelmixer=aa=0.85[k];"
                f"[v][k]overlay=0:H*{ROWS - 2.6}/{ROWS}:eof_action=pass",
                "-c:v", "libx264", "-preset", "veryslow", "-crf", "22", "-pix_fmt", "yuv420p",
                "-movflags", "+faststart", str(site / "demo.mp4")], check=True)
subprocess.run([*ff, "-ss", str(cues[-1][0] - first - 0.4), "-i", str(site / "demo.mp4"), "-frames:v", "1",
                str(site / "demo.png")], check=True)


def stamp(t):
    return f"{int(t // 60):02}:{t % 60:06.3f}"


ends = [t for t, _ in cues[1:]] + [end + 1]
(site / "demo.vtt").write_text("WEBVTT\n" + "".join(
    f"\n{stamp(max(0, a - first))} --> {stamp(b - first)}\n{text}\n"
    for (a, text), b in zip(cues, ends)))
shutil.rmtree(tmp)
print(f"recorded {end - first:.1f}s")
