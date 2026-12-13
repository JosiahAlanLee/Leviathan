"""Run a job folder through Inkling 2 Mini (local oMLX server) with tools scoped to that folder.

Usage: .venv/bin/python run_job.py JOB_DIR [--think medium] [--max-rounds 60] [--minutes 90]

What the model gets: list_files, read_file, write_file, run_check, finish. No shell, no network.
run_check runs a fixed, job-specific command under macOS sandbox-exec (no network, writes only
inside the job folder) and returns the output, so the model can test and fix its own work.
The runner always leaves STATUS.json, NOTES.md and INKLING-LOG.jsonl in the job folder.
"""
import argparse, base64, datetime as dt, io, json, os, re, subprocess, sys, time, traceback, urllib.error, urllib.request
from pathlib import Path

OMLX = os.environ.get("OMLX_URL", "http://127.0.0.1:11434")  # oMLX, OpenAI-compatible API
EFFORT = {"none": 0.1, "low": 0.3, "medium": 0.6, "high": 0.9}  # Inkling takes a numeric reasoning effort
THINK_BUDGET = int(os.environ.get("INKLING_THINK_BUDGET", "6000"))  # max thinking tokens per reply
MODEL = os.environ.get("INKLING_MODEL", "Inkling-2-Mini-oQ4e-mtp")  # oMLX model id = its folder name
VENV_PY = str(Path(__file__).parent / ".venv/bin/python")
PROTECTED = {"BRIEF.md", "AGENTS.md", "STATUS.json", "INKLING-LOG.jsonl"}
PROTECTED_DIRS = ("fixtures/", "ref/")
MAX_RESULT = 10000


def now():
    return dt.datetime.now().isoformat(timespec="seconds")


RUST_PROTECTED = {"AGENTS.md", "CLEANROOM.md", "LICENSE", "Cargo.toml", "Cargo.lock"}
RUST_PROTECTED_DIRS = (".git", ".github/", ".inkling/", "target/", "scripts/")
CARGO_TARGET = Path(os.environ.get("INKLING_CARGO_TARGET", str(Path.home() / ".cache/inkling-leviathan-target")))


def brief_checks(brief: str):
    """Commands from a 'Check command:' / 'check:' line in BRIEF.md, each in backticks. Lets any new job type get a
    real run_check without runner changes."""
    m = re.search(r"^\s*(?:[-*]\s*)?check(?:\s+commands?)?\s*:\s*(.+)$", brief, re.I | re.M)
    return re.findall(r"`([^`]+)`", m.group(1)) if m else []


class Job:
    def __init__(self, root: Path, think: str):
        self.root = root.resolve()
        self.think = think
        if (self.root / ".inkling" / "BRIEF.md").exists() and (self.root / "Cargo.toml").exists():
            self.kind, self.meta = "rust", self.root / ".inkling"
        else:
            self.kind = "generic"
            self.meta = self.root
        self.check_cmds = brief_checks((self.meta / "BRIEF.md").read_text()) if self.kind == "generic" else []
        self.status = {"state": "queued", "model": MODEL, "think": think, "job": self.root.name, "kind": self.kind,
                       "queued": now(), "rounds": 0, "gen_tokens": 0, "gen_seconds": 0.0,
                       "checks_run": 0, "last_check_ok": None, "files_written": []}
        self.log = open(self.meta / "INKLING-LOG.jsonl", "a")
        self.finished_summary = None
        self.auto_finished = False
        self.save_status()

    # ---------- bookkeeping ----------
    def save_status(self):
        s = dict(self.status)
        s["tok_per_s"] = round(s["gen_tokens"] / s["gen_seconds"], 1) if s["gen_seconds"] else None
        (self.meta / "STATUS.json").write_text(json.dumps(s, indent=2) + "\n")

    def record(self, **kw):
        self.log.write(json.dumps({"t": now(), **kw}) + "\n")
        self.log.flush()

    # ---------- path safety ----------
    def resolve(self, rel: str, for_write=False) -> Path:
        p = (self.root / rel).resolve()
        if p != self.root and self.root not in p.parents:
            raise ValueError(f"path {rel!r} is outside the job folder")
        r = str(p.relative_to(self.root))
        if self.kind == "rust":
            if for_write and r != ".inkling/NOTES.md" and (r in RUST_PROTECTED or r.startswith(RUST_PROTECTED_DIRS)
                                                         or r.endswith("Cargo.toml")):
                raise ValueError(f"{r} is read-only for this job (no dependency, CI, licence or "
                                 f"guide changes; ask in NOTES.md instead)")
        elif for_write and (r in PROTECTED or r.startswith(PROTECTED_DIRS)):
            raise ValueError(f"{r} is an input file and is read-only")
        return p

    def rel_files(self):
        if self.kind == "rust":
            r = subprocess.run(["git", "ls-files", "-co", "--exclude-standard"], cwd=self.root,
                               capture_output=True, text=True)
            return [f for f in r.stdout.splitlines() if not f.startswith(".inkling/")]
        return [str(p.relative_to(self.root)) for p in sorted(self.root.rglob("*"))
                if p.is_file() and "__pycache__" not in p.parts and p.name not in RUNNER_FILES]

    # ---------- tools ----------
    def replace_in_file(self, path, old, new):
        p = self.resolve(path, for_write=True)
        text = p.read_text()
        n = text.count(old)
        if n == 0:
            return "Not changed: `old` text was not found. Re-read the file and copy the text exactly."
        if n > 1:
            return f"Not changed: `old` text occurs {n} times. Include more surrounding lines so it is unique."
        p.write_text(text.replace(old, new, 1))
        rel = str(p.relative_to(self.root))
        if rel not in self.status["files_written"]:
            self.status["files_written"].append(rel)
        return f"Replaced 1 occurrence in {rel}."

    def search_code(self, pattern, path_contains=""):
        import re
        try:
            rx = re.compile(pattern)
        except re.error as e:
            return f"Bad regex: {e}"
        hits = []
        for f in self.rel_files():
            if path_contains and path_contains not in f:
                continue
            p = self.root / f
            if p.suffix.lower() in (".png", ".jpg", ".wav") or not p.is_file():
                continue
            try:
                for i, line in enumerate(p.read_text(errors="replace").splitlines(), 1):
                    if rx.search(line):
                        hits.append(f"{f}:{i}: {line.strip()[:200]}")
                        if len(hits) >= 120:
                            return "\n".join(hits) + "\n[stopped at 120 matches; narrow the pattern]"
            except OSError:
                pass
        return "\n".join(hits) or "No matches."

    def list_files(self):
        if self.kind == "rust":
            files = self.rel_files()
            return f"{len(files)} files (target/ and ignored files hidden):\n" + "\n".join(files)
        out = []
        for p in sorted(self.root.rglob("*")):
            if p.is_file() and "__pycache__" not in p.parts and p.name not in RUNNER_FILES:
                out.append(f"{p.relative_to(self.root)}  ({p.stat().st_size} bytes)")
        return "\n".join(out)

    def read_file(self, path, start_line=1, max_lines=250):
        p = self.resolve(path)
        if p.name in RUNNER_FILES:
            return ("That file belongs to the runner (progress bookkeeping), not to the job. Nothing in it needs "
                    "your attention; work from BRIEF.md and the input files.")
        if p.suffix.lower() in (".png", ".jpg", ".jpeg"):
            return "That is an image. Use run_check to get measurements of images."
        lines = p.read_text(errors="replace").splitlines()
        start = max(1, int(start_line or 1))
        # Floor of 120 lines: small chunks made the model crawl big files and never start writing.
        n = max(READ_FLOOR, min(int(max_lines or 250), 600))
        chunk = lines[start - 1:start - 1 + n]
        body = "\n".join(f"{i}\t{l[:400]}" for i, l in enumerate(chunk, start))
        more = f"\n[... {len(lines) - (start - 1 + n)} more lines; call read_file with start_line={start + n}]" \
            if start - 1 + n < len(lines) else "\n[end of file]"
        return f"{path}: {len(lines)} lines\n{body}{more}"

    def write_file(self, path, content):
        p = self.resolve(path, for_write=True)
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(content)
        rel = str(p.relative_to(self.root))
        if rel not in self.status["files_written"]:
            self.status["files_written"].append(rel)
        return f"Wrote {rel} ({len(content)} chars, {content.count(chr(10)) + 1} lines)."

    def sandboxed(self, args, timeout=180):
        extra = ""
        env = {"PATH": "/usr/bin:/bin", "PYTHONDONTWRITEBYTECODE": "1", "HOME": str(self.root),
               "MPLBACKEND": "Agg"}
        if self.kind == "rust":
            home = Path.home()
            CARGO_TARGET.mkdir(parents=True, exist_ok=True)
            extra = (f'(subpath "{CARGO_TARGET}") (subpath "{home}/.cargo/registry") '
                     f'(subpath "{home}/.cargo/git") (literal "{home}/.cargo/.package-cache") '
                     f'(literal "{home}/.cargo/.package-cache-mutate") (literal "{home}/.cargo/.global-cache")')
            env.update({"PATH": "/opt/homebrew/opt/rustup/bin:/usr/bin:/bin", "HOME": str(home),
                        "CARGO_HOME": f"{home}/.cargo", "RUSTUP_HOME": f"{home}/.rustup",
                        "CARGO_TARGET_DIR": str(CARGO_TARGET), "CARGO_NET_OFFLINE": "true",
                        "CARGO_TERM_COLOR": "never"})
        net = ('(allow network* (remote ip "localhost:*"))(allow network* (local ip "localhost:*"))'
               if self.kind == "rust" else "")  # loopback only (Leviathan's UDP bridge test)
        profile = (f"(version 1)(allow default)(deny network*){net}(deny file-write*)"
                   f'(allow file-write* (subpath "{self.root}") (subpath "/private/tmp") '
                   f'(subpath "/private/var/folders") (literal "/dev/null") {extra})')
        try:
            r = subprocess.run(["/usr/bin/sandbox-exec", "-p", profile, *args], cwd=self.root,
                               capture_output=True, text=True, timeout=timeout, env=env)
            return r.returncode, (r.stdout + r.stderr)
        except subprocess.TimeoutExpired:
            return -1, f"Timed out after {timeout}s."

    def run_check(self):
        self.status["checks_run"] += 1
        if self.kind == "rust":
            report, ok = self.check_rust()
        elif self.check_cmds:
            report, ok = self.check_generic()
        else:
            report, ok = "No check is defined for this job.", None
        self.status["last_check_ok"] = ok
        self.save_status()
        return report

    RUST_GATE = [
        ["cargo", "check", "-p", "leviathan-core", "--no-default-features"],
        ["cargo", "check", "-p", "leviathan-dsp", "--no-default-features"],
        ["cargo", "build", "--workspace", "--all-targets"],
        ["cargo", "test", "--workspace"],
    ]

    def check_rust(self):
        """The AGENTS.md verification gate: four commands, all must succeed with zero warnings."""
        import re
        parts, ok, total_warn = [], True, 0
        for cmd in self.RUST_GATE:
            code, out = self.sandboxed(cmd, timeout=1500)
            lines = out.splitlines()
            warns = [l for l in lines if re.match(r"^warning(\[\w+\])?: ", l)
                     and not re.search(r"generated \d+ warning", l)
                     and "packages contain code that will be rejected by a future version" not in l]
            errs = [i for i, l in enumerate(lines) if re.match(r"^error(\[\w+\])?: ", l)]
            total_warn += len(warns)
            step_ok = code == 0 and not warns
            ok &= step_ok
            head = f"$ {' '.join(cmd)}   (exit {code}, {len(warns)} warning(s)) {'OK' if step_ok else 'FAIL'}"
            if step_ok:
                tests = [l for l in lines if l.startswith("test result:")]
                parts.append(head + ("\n" + "\n".join(tests) if tests else ""))
                continue
            # Show each diagnostic with a little context, then failing tests.
            shown, keep = [], set()
            for i, l in enumerate(lines):
                if re.match(r"^(warning|error)(\[\w+\])?: ", l) and not re.search(r"generated \d+ warning", l):
                    keep.update(range(i, min(i + 14, len(lines))))
            fails = [l for l in lines if l.startswith(("test result:", "failures:", "---- ")) or "panicked at" in l]
            shown = [lines[i] for i in sorted(keep)][:220]
            parts.append(head + "\n" + "\n".join(shown) + ("\n" + "\n".join(fails[:60]) if fails else ""))
            if errs or code != 0:
                parts.append("(stopped the gate at the first failing step)")
                break
        code, out = self.sandboxed(["cargo", "fmt", "--all", "--check"], timeout=120)
        parts.append(f"$ cargo fmt --all --check   (exit {code}; informational, not part of the gate)"
                     + (f"\n{out[:1500]}" if code else ""))
        summary = "GATE PASSED: all four steps green, zero warnings." if ok else \
            f"GATE FAILED ({total_warn} warning(s) counted so far)."
        return summary + "\n\n" + "\n\n".join(parts), ok

    def check_generic(self):
        """Run the brief's own check commands (sh, sandboxed; `python` means the job venv's Python)."""
        parts, ok = [], True
        for cmd in self.check_cmds:
            real = re.sub(r"(^|[|;&]\s*)python3?(?=\s)", lambda m: m.group(1) + VENV_PY + " -E -s", cmd)
            code, out = self.sandboxed(["/bin/sh", "-c", real], timeout=120)
            ok &= code == 0
            body = out if len(out) <= 3500 else out[:1200] + "\n[...]\n" + out[-2300:]
            parts.append(f"$ {cmd}   (exit {code}) {'OK' if code == 0 else 'FAIL'}\n{body}".rstrip())
        head = "ALL CHECKS PASSED." if ok else "CHECK FAILED (see the first FAIL below; fix that first)."
        return head + "\n\n" + "\n\n".join(parts), ok

    def has_check(self):
        return self.kind == "rust" or bool(self.check_cmds)

    def finish(self, summary):
        self.finished_summary = summary
        return "Finished. The runner will stop now."

    TOOL_SPECS = [
        {"name": "list_files", "description": "List every file in the job folder with sizes.",
         "parameters": {"type": "object", "properties": {}}},
        {"name": "read_file", "description": "Read a text file in the job folder, with line numbers, in chunks.",
         "parameters": {"type": "object", "properties": {
             "path": {"type": "string", "description": "Path relative to the job folder."},
             "start_line": {"type": "integer", "description": "First line to show (default 1)."},
             "max_lines": {"type": "integer", "description": "How many lines to show (default 250, max 600)."}},
             "required": ["path"]}},
        {"name": "write_file", "description": "Create or overwrite a file in the job folder with the full content given.",
         "parameters": {"type": "object", "properties": {
             "path": {"type": "string", "description": "Path relative to the job folder."},
             "content": {"type": "string", "description": "The complete file content."}},
             "required": ["path", "content"]}},
        {"name": "replace_in_file", "description": "Edit a file by replacing one exact, unique block of text. "
                                                   "Prefer this over write_file for existing large files.",
         "parameters": {"type": "object", "properties": {
             "path": {"type": "string"},
             "old": {"type": "string", "description": "Exact existing text (must occur exactly once)."},
             "new": {"type": "string", "description": "Replacement text."}},
             "required": ["path", "old", "new"]}},
        {"name": "search_code", "description": "Regex search over the job's files. Returns path:line: text.",
         "parameters": {"type": "object", "properties": {
             "pattern": {"type": "string", "description": "Python regular expression."},
             "path_contains": {"type": "string", "description": "Only search paths containing this text."}},
             "required": ["pattern"]}},
        {"name": "run_check", "description": "Run this job's fixed test command in a sandbox and return its output. "
                                             "Use it after writing code, then fix what it reports.",
         "parameters": {"type": "object", "properties": {}}},
        {"name": "finish", "description": "Call once when the job is complete (or cannot be completed), after NOTES.md "
                                          "is written. Give a short summary of files changed and anything unfinished.",
         "parameters": {"type": "object", "properties": {"summary": {"type": "string"}}, "required": ["summary"]}},
    ]


READ_FLOOR = 120
# Written by the runner, not inputs. Showing them made the model poll STATUS.json for 40 rounds (2026-11-25).
RUNNER_FILES = {"STATUS.json", "INKLING-LOG.jsonl", "FINAL-CHECK.txt"}
CTX_BUDGET_CHARS = 48_000  # JSON-escaped chars; Rust code runs ~2.5 chars/token. ~27k-token prompts hit Metal OOM on 36 GB


NUM_PREDICT = 12288
STALL = os.environ.get("INKLING_STALL", "1") == "1"
KEEP_THINKING = os.environ.get("INKLING_KEEP_THINKING", "1") == "1"
THINK_KEEP_CHARS = 4000
STALL_ROUNDS = 5  # rounds without an edit after a failing check before reading is switched off


def compact(messages, keep_recent=6):
    """Shrink old turns so context (and GPU memory) stays bounded: old write_file bodies and old tool
    results are replaced by short stubs. The files themselves are on disk and can be re-read."""
    out, n = [], len(messages)
    for i, m in enumerate(messages):
        if i >= n - keep_recent or m["role"] in ("system",) or i == 1:
            out.append(m)
            continue
        m = dict(m)
        if m.get("thinking"):
            m.pop("thinking")  # only recent turns keep their reasoning
        if m.get("images"):
            m.pop("images")
            m["content"] = m.get("content", "") + "\n[image removed by runner to save memory]"
        if m["role"] == "tool" and len(m.get("content", "")) > 800:
            m["content"] = m["content"][:600] + "\n[... older result trimmed by runner; re-run the tool if needed]"
        if m.get("tool_calls"):
            calls = []
            for c in m["tool_calls"]:
                f = dict(c["function"])
                args = dict(f.get("arguments") or {})
                if "content" in args and len(args["content"]) > 300:
                    args["content"] = f"<{len(args['content'])} chars written; read the file to see it>"
                f["arguments"] = args
                calls.append({**c, "function": f})
            m["tool_calls"] = calls
        out.append(m)
    return out


def _size(ms):
    return sum(len(json.dumps({k: v for k, v in m.items() if k != "images"})) + 6000 * len(m.get("images") or [])
               for m in ms)


def fit(messages, budget):
    """Compact with fewer and fewer untouched recent turns until the history fits the character budget.
    Trimmed stubs still pile up over many rounds, so if it is still too big, drop the oldest turns
    (keeping the system prompt and the brief) and say so."""
    if _size(messages) <= budget:
        return messages
    for keep in (6, 4, 2):
        out = compact(messages, keep)
        if _size(out) <= budget * 0.7:  # headroom: the next rounds append without rewriting the prefix again
            return out
    head, tail, dropped = out[:2], out[2:], 0
    while len(tail) > 2 and _size(head + tail) > budget:
        tail.pop(0)
        dropped += 1
        while tail and tail[0]["role"] == "tool":  # never leave a tool result without its call
            tail.pop(0)
            dropped += 1
    note = {"role": "user", "content": f"[Runner: {dropped} older messages were dropped to save memory. The files "
            "on disk are current, including any edits you already made. Do not re-read everything; act on what you "
            "need now.]"}
    return head + [note] + tail


def chat(messages, tools, think, temperature=None):
    """One model call. On HTTP 500 (Metal out-of-memory) wait, shrink the
    history further and retry, instead of failing the whole job. Compaction is written back into `messages`
    so the prefix stays identical between rounds and the server can reuse its prompt cache."""
    for attempt, budget in enumerate((CTX_BUDGET_CHARS, CTX_BUDGET_CHARS * 2 // 3, CTX_BUDGET_CHARS // 2)):
        try:
            fitted = fit(messages, budget)
            if fitted is not messages:
                messages[:] = fitted
            return _chat(messages, tools, think, temperature)
        except urllib.error.HTTPError as e:
            if e.code != 500 or attempt == 2:
                raise
            print(f"[{now()}] HTTP 500 from the model server (likely GPU out-of-memory); retrying with a smaller history",
                  flush=True)
            time.sleep(30)


def to_openai(messages):
    """The runner keeps history in its own simple shape; convert it for the OpenAI-style API. Deterministic,
    so an unchanged history converts to an identical prefix and the server's prompt cache is reused."""
    out, pending, n = [], [], 0
    for m in messages:
        o = {"role": m["role"], "content": m.get("content", "")}
        if m.get("images"):
            o["content"] = [{"type": "text", "text": m.get("content", "")}] + [
                {"type": "image_url", "image_url": {"url": "data:image/png;base64," + b}} for b in m["images"]]
        if m["role"] == "assistant":
            if m.get("thinking"):
                o["reasoning_content"] = m["thinking"]
            if m.get("tool_calls"):
                o["tool_calls"], pending = [], []
                for c in m["tool_calls"]:
                    n += 1
                    f = c["function"]
                    args = f.get("arguments")
                    o["tool_calls"].append({"id": f"call_{n}", "type": "function", "function": {
                        "name": f["name"], "arguments": args if isinstance(args, str) else json.dumps(args or {})}})
                    pending.append(f"call_{n}")
        elif m["role"] == "tool":
            o["tool_call_id"] = pending.pop(0) if pending else f"call_{n}"
        out.append(o)
    return out


def from_openai(r):
    """Shape the reply the way the rest of the runner expects."""
    ch = r["choices"][0]
    m, u = ch["message"], r.get("usage") or {}
    calls = []
    for c in m.get("tool_calls") or []:
        f = c.get("function") or {}
        args = f.get("arguments")
        if isinstance(args, str):
            try:
                args = json.loads(args) if args.strip() else {}
            except ValueError:
                args = {"_unparsed": args}
        calls.append({"function": {"name": f.get("name", ""), "arguments": args or {}}})
    gen_s = u.get("generation_duration")
    if gen_s is None and u.get("generation_tokens_per_second"):
        gen_s = (u.get("completion_tokens") or 0) / u["generation_tokens_per_second"]
    return {"message": {"content": m.get("content") or "", "thinking": m.get("reasoning_content") or "",
                        "tool_calls": calls},
            "eval_count": u.get("completion_tokens") or 0, "eval_duration": int((gen_s or 0) * 1e9),
            "prompt_eval_count": u.get("prompt_tokens"),
            "prompt_eval_duration": int((u.get("prompt_eval_duration") or 0) * 1e9),
            "cached_tokens": (u.get("prompt_tokens_details") or {}).get("cached_tokens"),
            "done_reason": "length" if ch.get("finish_reason") == "length" else "stop"}


def _chat(messages, tools, think, temperature=None):
    body = {"model": MODEL, "messages": to_openai(messages),
            "tools": [{"type": "function", "function": t} for t in tools],
            "reasoning_effort": EFFORT.get(think, 0.6), "thinking_budget": THINK_BUDGET,
            "max_tokens": NUM_PREDICT, "stream": False}
    if temperature is not None:
        body["temperature"] = temperature
    req = urllib.request.Request(f"{OMLX}/v1/chat/completions", json.dumps(body).encode(),
                                 {"Content-Type": "application/json"})
    with urllib.request.urlopen(req, timeout=3600) as r:
        return from_openai(json.load(r))


CHECK_HELP = {
    "rust": "run_check runs the AGENTS.md verification gate offline in a sandbox: `cargo check -p leviathan-core "
            "--no-default-features`, `cargo check -p leviathan-dsp --no-default-features`, `cargo build --workspace "
            "--all-targets`, `cargo test --workspace`. It passes only with every step green AND zero warnings, and "
            "also reports `cargo fmt --check` (informational). It can take several minutes; don't call it after "
            "every tiny edit, batch your edits first.",
}


FORCE_WRITE_ROUND = 40
WRAPUP_AFTER_PASS = 3    # free rounds after a passing check before the runner asks for NOTES + finish
WRAPUP_GRACE = 4         # rounds allowed for NOTES + finish before the runner finishes the job itself
WRAPUP_TOOLS = {"write_file", "finish"}
EDIT_ONLY = {"replace_in_file", "write_file", "finish"}

NUDGE_ROUNDS = {
    15: "Runner: {rounds} rounds spent and nothing written yet. You have read enough to start. Make your first "
        "edit now (for a Rust test job: add one or two tests to the existing #[cfg(test)] module with replace_in_file), then "
        "run_check. Read more only when a specific test needs it.",
    28: "Runner: {rounds} rounds and still no edits; {left} rounds remain. Write tests now from what you already "
        "know. A small, passing set of tests is a success; no edits at all is a failure.",
    42: "Runner: final warning, {left} rounds remain and nothing is written. Make your edit and run_check in the "
        "next round, then write .inkling/NOTES.md and finish.",
}


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("job")
    ap.add_argument("--think", default="medium")
    ap.add_argument("--max-rounds", type=int, default=60)
    ap.add_argument("--minutes", type=float, default=90)
    ap.add_argument("--temperature", type=float, default=None)
    ap.add_argument("--no-auto-check", action="store_true", help="do not run the check automatically after edits")
    a = ap.parse_args()
    job = Job(Path(a.job).expanduser(), a.think)
    agents = (job.root.parent / "AGENTS.md").read_text() if (job.root.parent / "AGENTS.md").exists() else ""
    brief = (job.meta / "BRIEF.md").read_text()

    check_help = CHECK_HELP.get(job.kind, "")
    if job.check_cmds:
        check_help = ("run_check runs the brief's check commands, sandboxed, in the job folder (`python` is Python 3 "
                      "with the standard library, Pillow and numpy): " + "; ".join(f"`{c}`" for c in job.check_cmds)
                      + ". It passes only if every command exits 0.")
    if job.kind == "rust":
        system = (
            "You are Inkling, working unattended on a Rust codebase (Leviathan, a tracker/synth app). Nobody can answer "
            "questions. You are in a private git worktree on your own branch; the user reviews the diff afterwards.\n\n"
            f"The repository's AGENTS.md (binding rules; obey them exactly):\n{(job.root / 'AGENTS.md').read_text()}\n\n"
            "Runner rules:\n"
            "- No internet and no shell. Your tools: list_files, read_file (chunks), search_code (regex), "
            "replace_in_file (preferred for edits), write_file (new files or full rewrites), run_check, finish.\n"
            f"- {CHECK_HELP['rust']}\n"
            "- Clean-room: write original code only. Never reproduce code from other projects from memory.\n"
            "- You cannot change Cargo.toml / Cargo.lock (no new dependencies), CI, AGENTS.md, CLEANROOM.md or LICENSE.\n"
            "- Keep the change as small as the task allows. Read the code you touch before editing it; match the "
            "existing style. Add unit tests for new logic.\n"
            "- Do NOT edit ROADMAP.md unless the brief asks you to.\n"
            "- If the task cannot be done within these rules (for example it needs a dependency the crate does not "
            "have), do not keep searching: write .inkling/NOTES.md explaining exactly what blocks it and call finish. "
            "That is a useful result; looping until the round limit is not.\n"
            "- The upstream code is not rustfmt-clean, so `cargo fmt --check` already fails before you start. Never "
            "reformat code you are not otherwise changing; keep the diff focused.\n"
            "Work method: understand the relevant code with search_code/read_file, edit, run_check, fix every error "
            "AND warning, repeat until 'GATE PASSED'. Then write .inkling/NOTES.md (what you changed and why, files "
            "touched, the last gate result, anything unfinished or uncertain) and call finish."
        )
    else:
        system = (
        "You are Inkling, working unattended on a job sent by another agent. Nobody can answer questions.\n"
        f"House rules for job folders:\n{agents}\n"
        "Adjustments for this runner: you cannot run arbitrary shell commands, but you DO have a run_check tool that "
        f"runs this job's fixed test command in a sandbox. {check_help}\n"
        "Work method: read the brief and the inputs you need (in chunks; do not read huge files whole), write the "
        "deliverables with write_file (always complete file contents), run_check, fix what fails, repeat. Keep going "
        "until the checks pass or you are sure you cannot finish. Then write NOTES.md as the brief asks (include what "
        "the last run_check showed), and call finish. Never edit input files. Be concise in prose; spend effort on the work.\n"
        "Write a complete first version early, within your first two or three replies, even if you are unsure of "
        "details, and let run_check show you what is wrong. Do not try to work every case out in your head first: "
        "a reply that only thinks and writes nothing is wasted."
        )
    first = {"role": "user", "content": f"Job folder: {job.root.name}\n\nBRIEF.md:\n\n{brief}\n\n"
                                        f"Files present:\n{job.list_files()}"}
    messages = [{"role": "system", "content": system}, first]

    job.status.update(state="running", started=now())
    job.save_status()
    job.record(event="start", kind=job.kind, think=a.think)
    deadline = time.time() + a.minutes * 60
    tools = {t["name"]: getattr(job, t["name"]) for t in Job.TOOL_SPECS}
    error = None
    nudged = False
    seen = {}
    forced = False
    passed_at = None      # round of the latest passing run_check with no code edit since
    wrapup_at = None      # round the runner asked for NOTES + finish
    notes_rel = ".inkling/NOTES.md" if job.kind == "rust" else "NOTES.md"
    overflows, low_until = 0, 0   # replies cut off inside thinking; rounds that run with less thinking
    auto_check = job.has_check() and job.kind != "rust" and not a.no_auto_check
    levels = ["none", "low", "medium", "high"]
    last_fail = None        # (round, report) of the latest failing check
    last_edit_round = 0
    stall_until = 0
    try:
        while job.finished_summary is None:
            if job.status["rounds"] >= a.max_rounds:
                error = f"stopped: reached {a.max_rounds} rounds"
                break
            if time.time() > deadline:
                error = f"stopped: reached {a.minutes} minutes"
                break
            if not job.status["files_written"] and job.status["rounds"] in NUDGE_ROUNDS:
                left = a.max_rounds - job.status["rounds"]
                messages.append({"role": "user", "content": NUDGE_ROUNDS[job.status["rounds"]].format(
                    rounds=job.status["rounds"], left=left)})
                job.record(event="nudge", round=job.status["rounds"])
            if passed_at and wrapup_at and job.status["rounds"] - wrapup_at >= WRAPUP_GRACE:
                job.auto_finished = True
                job.record(event="auto_finish", round=job.status["rounds"], passed_at=passed_at)
                break
            if passed_at and not wrapup_at and job.status["rounds"] - passed_at >= WRAPUP_AFTER_PASS:
                wrapup_at = job.status["rounds"]
                messages.append({"role": "user", "content": (
                    f"Runner: the check passed at round {passed_at} and nothing has broken it since, so the job is done. "
                    f"Do not change any more code. Now write {notes_rel} with write_file (what you made and how, "
                    "settings or seeds, the last check result, anything unfinished or uncertain), then call finish. "
                    f"Your only tools are write_file (for {notes_rel} only) and finish.")})
                job.record(event="wrapup", round=job.status["rounds"], passed_at=passed_at)
            job.status["rounds"] += 1
            specs = Job.TOOL_SPECS
            if wrapup_at:
                specs = [t for t in Job.TOOL_SPECS if t["name"] in WRAPUP_TOOLS]
            if (STALL and last_fail and not wrapup_at and job.status["rounds"] > stall_until
                    and job.status["rounds"] - max(last_fail[0], last_edit_round) >= STALL_ROUNDS):
                stall_until = job.status["rounds"] + 3
                first = "\n".join(last_fail[1].splitlines()[:40])
                messages.append({"role": "user", "content": (
                    f"Runner: the last check failed and {STALL_ROUNDS} rounds have passed without an edit. Reading, "
                    "listing and searching are switched off for 3 rounds. Here is the start of that check output again:\n\n"
                    f"{first}\n\nFix the first error now with replace_in_file or write_file, then run_check.")})
                job.record(event="stall_break", round=job.status["rounds"])
            if job.status["rounds"] <= stall_until:
                specs = [t for t in specs if t["name"] in EDIT_ONLY | {"run_check"}]
            if not job.status["files_written"] and job.status["rounds"] > FORCE_WRITE_ROUND:
                specs = [t for t in Job.TOOL_SPECS if t["name"] in EDIT_ONLY]
                if not forced:
                    forced = True
                    messages.append({"role": "user", "content": "Runner: reading and searching are now switched off "
                                     "because nothing has been written in 40 rounds. Your only tools are "
                                     "replace_in_file, write_file and finish. Write your change now from what you know; "
                                     "if you truly cannot, write .inkling/NOTES.md explaining why and call finish."})
                    job.record(event="force_write", round=job.status["rounds"])
            think = a.think
            if job.status["rounds"] <= low_until and a.think in levels:
                think = levels[max(0, levels.index(a.think) - min(overflows, 2))]
            r = chat(messages, specs, think, a.temperature)
            if "error" in r:
                raise RuntimeError(r["error"])
            m = r["message"]
            job.status["gen_tokens"] += r.get("eval_count", 0)
            job.status["gen_seconds"] += r.get("eval_duration", 0) / 1e9
            job.save_status()
            calls = m.get("tool_calls") or []
            job.record(event="assistant", round=job.status["rounds"], content=m.get("content", ""),
                       thinking_chars=len(m.get("thinking") or ""), tool_calls=[c["function"] for c in calls],
                       eval_count=r.get("eval_count"), done_reason=r.get("done_reason"), think=think,
                       prompt_tokens=r.get("prompt_eval_count"),
                       prefill_s=round((r.get("prompt_eval_duration") or 0) / 1e9, 1))
            if not calls and r.get("done_reason") == "length" and not (m.get("content") or "").strip():
                # The whole output allowance went on thinking. Not the model ending the job: discard the reply,
                # say what happened, and run the next few rounds with less thinking.
                overflows += 1
                job.status["think_overflows"] = overflows
                job.record(event="think_overflow", round=job.status["rounds"], count=overflows)
                if overflows >= 4:
                    error = f"stopped: thinking used the whole {NUM_PREDICT}-token allowance {overflows} times"
                    break
                low_until = job.status["rounds"] + 3
                messages.append({"role": "user", "content": (
                    f"Runner: your last reply spent its whole {NUM_PREDICT}-token allowance thinking and produced "
                    "nothing, so it was discarded. Think briefly now. "
                    + ("Call write_file with a complete first version of the deliverable in this reply; run_check "
                       "will show you what is wrong and you can fix it after." if not job.status["files_written"] else
                       "Make your next edit or tool call in this reply; work in small steps."))})
                continue
            thought = (m.get("thinking") or "") if KEEP_THINKING else ""
            if len(thought) > THINK_KEEP_CHARS:  # keep the end, where the decision is
                thought = "[...] " + thought[-THINK_KEEP_CHARS:]
            messages.append({"role": "assistant", "content": m.get("content", ""), "tool_calls": calls or None,
                             **({"thinking": thought} if thought else {})})
            if not calls:
                if nudged:
                    error = "stopped: model ended without calling finish"
                    break
                nudged = True
                messages.append({"role": "user", "content": "Continue the job using the tools. When it is done, "
                                 "write NOTES.md and call finish."})
                continue
            edited, checked = False, False
            for c in calls:
                name, args = c["function"]["name"], c["function"].get("arguments") or {}
                print(f"[{now()}] round {job.status['rounds']}: {name} "
                      f"{args.get('path', '') if isinstance(args, dict) else ''}", flush=True)
                try:
                    if wrapup_at and name == "write_file" and isinstance(args, dict) and \
                            str(Path(str(args.get("path", ""))).as_posix()).lstrip("./") != notes_rel.lstrip("./"):
                        result = f"Refused: the job is done; only {notes_rel} may be written now. Then call finish."
                    elif wrapup_at and name not in WRAPUP_TOOLS:
                        result = f"Refused: the job is done. Write {notes_rel}, then call finish."
                    else:
                        result = str(tools[name](**args)) if name in tools else f"Unknown tool {name}."
                except Exception as e:
                    result = f"Tool error: {type(e).__name__}: {e}"
                if name == "run_check" and not result.startswith("Refused"):
                    checked = True
                    passed_at = job.status["rounds"] if job.status["last_check_ok"] else None
                    last_fail = None if job.status["last_check_ok"] else (job.status["rounds"], result)
                elif name in ("write_file", "replace_in_file") and not result.startswith(("Refused", "Tool error", "Not changed")):
                    path = str(args.get("path", "")) if isinstance(args, dict) else ""
                    if path.lstrip("./") != notes_rel.lstrip("./"):
                        passed_at = None  # code changed after the pass; it must pass again
                        edited = True
                        last_edit_round = job.status["rounds"]
                key = json.dumps([name, args], sort_keys=True)
                seen[key] = seen.get(key, 0) + 1
                if seen[key] >= 3:
                    result += (f"\n\n[Runner: you have made this exact call {seen[key]} times and the answer will "
                               "not change. Act on it: edit, or if you are blocked, write .inkling/NOTES.md "
                               "saying why and call finish.]")
                if len(result) > MAX_RESULT:
                    result = result[:MAX_RESULT] + f"\n[... truncated {len(result) - MAX_RESULT} chars]"
                job.record(event="tool", name=name, args={k: (v if k != "content" else f"<{len(v)} chars>")
                                                           for k, v in (args or {}).items()}, result=result[:3000])
                messages.append({"role": "tool", "tool_name": name, "content": result})
            if auto_check and edited and not checked and not wrapup_at and job.finished_summary is None:
                # Close the loop without spending a round: the model sees the check output right after its edit.
                report = job.run_check()
                passed_at = job.status["rounds"] if job.status["last_check_ok"] else None
                last_fail = None if job.status["last_check_ok"] else (job.status["rounds"], report)
                job.record(event="auto_check", round=job.status["rounds"], ok=job.status["last_check_ok"],
                           result=report[:3000])
                if len(report) > MAX_RESULT:
                    report = report[:MAX_RESULT] + f"\n[... truncated {len(report) - MAX_RESULT} chars]"
                messages.append({"role": "user", "content": "Runner: I ran the check after your edit.\n\n" + report
                                 + ("\n\nIt passes. Write NOTES.md and call finish." if job.status["last_check_ok"]
                                    else "\n\nFix the first failure, then edit again.")})
    except Exception as e:
        error = f"runner error: {type(e).__name__}: {e}"
        job.record(event="error", trace=traceback.format_exc())

    # Always run a final check and always leave NOTES.md.
    final = job.run_check() if job.has_check() else ""
    job.record(event="final_check", result=final[:6000])
    (job.meta / "FINAL-CHECK.txt").write_text(f"Final check run by the Mac runner at {now()}\n\n{final}\n")
    final_ok = job.status.get("last_check_ok") is True
    made_something = any(f.lstrip("./") != notes_rel.lstrip("./") for f in job.status["files_written"])
    if job.finished_summary is None and final_ok and made_something and (job.auto_finished or (error or "").startswith("stopped: reached")):
        job.finished_summary = ("Runner: the final check passes, but the model did not call finish"
                                + (" after being asked to wrap up." if job.auto_finished else f" ({error})."))
        job.status["auto_finished"] = True
        error = None
    if not (job.meta / "NOTES.md").exists():
        (job.meta / "NOTES.md").write_text(
            f"# NOTES (written by the runner, not the model)\n\nThe model did not write NOTES.md.\n\n"
            f"- Outcome: {error or ('final check passes; model did not finish' if job.status.get('auto_finished') else 'model called finish without NOTES.md')}\n- Rounds: {job.status['rounds']}\n"
            f"- Files written: {', '.join(job.status['files_written']) or 'none'}\n"
            f"- Final check: see FINAL-CHECK.txt\n- Full trace: INKLING-LOG.jsonl\n")
    job.status.update(state="done" if job.finished_summary and not error else "failed", finished=now(),
                      error=error, summary=job.finished_summary)
    job.save_status()
    print(json.dumps({k: job.status.get(k) for k in ("state", "rounds", "gen_tokens", "checks_run", "last_check_ok",
                                                      "files_written", "error")}, indent=1))
    print("SUMMARY:", job.finished_summary)


if __name__ == "__main__":
    sys.exit(main())
