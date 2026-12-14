"""Keep Inkling busy on Leviathan, one job at a time.

Loop:
  1. Leviathan: the oldest brief in queue/leviathan/pending/ runs via leviathan-job. If the gate passed and
     the scope guard holds, the branch is committed, pushed and opened as a DRAFT pull request.
     Briefs move to done/ or failed/.
  2. When the Leviathan backlog is empty, a test-coverage brief is generated for the least-tested module.
  3. Leviathan work pauses while MAX_OPEN_PRS Inkling PRs are open, so review never piles up.

Brief format (Markdown with a small header):
    ---
    slug: short-name            (branch inkling/<slug>)
    title: Pull request title
    scope: tests | code         (tests: the diff may only touch test code)
    base: main                  (optional; a branch name to stack on)
    ---
    The brief itself...

Files: queue/STATE.md (human-readable status), queue/daemon.log, queue/PAUSE (create it to pause the queue).
"""
import json, os, re, subprocess, sys, time, traceback
from datetime import datetime
from pathlib import Path

HOME = Path.home()
HERE = Path(__file__).resolve().parent
Q = Path(os.environ.get("INKLING_QUEUE_DIR", str(HERE / "state")))     # STATE.md, daemon.log, PAUSE, briefs
LEV = Q / "leviathan"
JOBS = HERE                                                              # run_job.py and leviathan-job
AGENT_JOBS = Path(os.environ.get("INKLING_WORKTREES", str(HOME / "inkling-worktrees")))
REPO = Path(os.environ.get("LEVIATHAN_REPO", str(HOME / "Leviathan")))  # a clone; jobs get worktrees of it
GH_REPO = os.environ.get("LEVIATHAN_GH_REPO", "JosiahAlanLee/Leviathan")
MAX_OPEN_PRS = 5
IDLE_SLEEP = 600
CARGO_PATH = "/opt/homebrew/opt/rustup/bin:/opt/homebrew/bin:/usr/bin:/bin:/usr/sbin:/sbin"
for d in ("pending", "done", "failed"):
    (LEV / d).mkdir(parents=True, exist_ok=True)


def log(msg):
    line = f"[{datetime.now():%Y-%m-%d %H:%M:%S}] {msg}"
    print(line, flush=True)
    with open(Q / "daemon.log", "a") as f:
        f.write(line + "\n")


def sh(args, cwd=None, check=False, timeout=None, env_extra=None):
    env = {**os.environ, "PATH": CARGO_PATH, **(env_extra or {})}
    r = subprocess.run(args, cwd=cwd, capture_output=True, text=True, timeout=timeout, env=env)
    if check and r.returncode:
        raise RuntimeError(f"{' '.join(map(str, args))} failed ({r.returncode}): {r.stderr.strip()[-800:]}")
    return r


def set_state(text):
    (Q / "STATE.md").write_text(f"# Inkling queue\n\nUpdated {datetime.now():%Y-%m-%d %H:%M}\n\n{text}\n")


# ---------------- Leviathan ----------------
def parse_brief(path: Path):
    text = path.read_text()
    m = re.match(r"^---\n(.*?)\n---\n(.*)$", text, re.S)
    if not m:
        raise ValueError(f"{path.name}: missing --- header")
    meta = dict(re.findall(r"^(\w+):\s*(.+?)\s*$", m.group(1), re.M))
    for k in ("slug", "title", "scope"):
        if k not in meta:
            raise ValueError(f"{path.name}: header needs {k}")
    if not re.fullmatch(r"[a-z0-9][a-z0-9-]*", meta["slug"]):
        raise ValueError(f"{path.name}: bad slug")
    return meta, m.group(2).strip() + "\n"


def open_inkling_prs():
    r = sh(["gh", "pr", "list", "--repo", GH_REPO, "--state", "open", "--json", "number,headRefName",
            "--limit", "100"])
    if r.returncode:
        return None
    return [p for p in json.loads(r.stdout) if p["headRefName"].startswith("inkling/")]


def branch_exists(name):
    local = sh(["git", "-C", str(REPO), "rev-parse", "--verify", "-q", f"refs/heads/inkling/{name}"]).returncode == 0
    remote = bool(sh(["git", "-C", str(REPO), "ls-remote", "--heads", "origin", f"inkling/{name}"]).stdout.strip())
    return local or remote


def scope_violations(wt: Path, scope: str):
    """For scope=tests, every changed line must sit inside a #[cfg(test)] module or a tests/ directory."""
    if scope != "tests":
        return []
    bad = []
    names = sh(["git", "diff", "--name-only"], cwd=wt).stdout.split()
    names += sh(["git", "ls-files", "--others", "--exclude-standard"], cwd=wt).stdout.split()
    for f in names:
        if f in ("Cargo.lock",):
            continue
        if "/tests/" in f or f.startswith("tests/"):
            continue
        if not f.endswith(".rs"):
            bad.append(f"{f}: not a Rust test file")
            continue
        lines = (wt / f).read_text().splitlines()
        test_start = next((i + 1 for i, l in enumerate(lines) if l.strip() == "#[cfg(test)]"), None)
        diff = sh(["git", "diff", "-U0", "--", f], cwd=wt).stdout
        for m in re.finditer(r"^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@", diff, re.M):
            new_start = int(m.group(3))
            old_count = int(m.group(2) or 1)
            if test_start is None or new_start < test_start or (old_count and int(m.group(1)) < test_start):
                bad.append(f"{f}: change at line {new_start} is outside the test module (starts {test_start})")
    return bad


def gh_push(wt: Path, branch: str):
    sh(["git", "-c", "credential.helper=", "-c", "credential.helper=!gh auth git-credential", "push", "-q",
        f"https://github.com/{GH_REPO}.git", f"{branch}:{branch}"], cwd=wt, check=True)


def run_leviathan(brief_path: Path):
    meta, body = parse_brief(brief_path)
    slug, scope, base = meta["slug"], meta["scope"], meta.get("base", "main")
    wt = AGENT_JOBS / f"leviathan-{slug}"
    if wt.exists() or branch_exists(slug):
        log(f"Leviathan {slug}: worktree or branch already exists, skipping")
        brief_path.rename(LEV / "failed" / brief_path.name)
        return
    log(f"Leviathan job: {slug} (scope {scope}, base {base})")
    set_state(f"Running Leviathan job `{slug}`: {meta['title']}")
    tmp = Q / f".brief-{slug}.md"
    tmp.write_text(body)
    r = sh([str(JOBS / "leviathan-job"), slug, str(tmp)], timeout=3 * 3600,
           env_extra={"LEVIATHAN_BASE": base, "INKLING_MINUTES": "75"})
    tmp.unlink(missing_ok=True)
    (LEV / "failed").mkdir(exist_ok=True)
    st_path = wt / ".inkling" / "STATUS.json"
    st = json.loads(st_path.read_text()) if st_path.exists() else {}
    final = (wt / ".inkling" / "FINAL-CHECK.txt").read_text() if (wt / ".inkling" / "FINAL-CHECK.txt").exists() else ""
    changed = sh(["git", "status", "--porcelain"], cwd=wt).stdout if wt.exists() else ""
    changed = [l for l in changed.splitlines() if not l.endswith("Cargo.lock")]
    problems = []
    if r.returncode:
        problems.append(f"leviathan-job exited {r.returncode}: {r.stderr.strip()[-400:]}")
    if st.get("state") != "done":
        problems.append(f"job state {st.get('state')}: {st.get('error')}")
    if "GATE PASSED" not in final:
        problems.append("final gate did not pass")
    if not changed:
        problems.append("no changes")
    problems += scope_violations(wt, scope) if wt.exists() else []
    if problems:
        log(f"Leviathan {slug}: FAILED, kept locally in {wt}: " + "; ".join(problems))
        (wt / ".inkling" / "QUEUE-RESULT.txt").write_text("Not published:\n- " + "\n- ".join(problems) + "\n") \
            if wt.exists() else None
        brief_path.rename(LEV / "failed" / brief_path.name)
        return

    notes = (wt / ".inkling" / "NOTES.md").read_text() if (wt / ".inkling" / "NOTES.md").exists() else ""
    gate = final.split("$ cargo fmt")[0].strip()
    files = [l[3:] for l in changed]
    sh(["git", "add", "--", *files], cwd=wt, check=True)
    msg = (f"{meta['title']}\n\n{meta.get('summary', st.get('summary') or '')}\n\n"
           f"Written by Inkling 2 Mini running locally (unattended queue job; not yet reviewed).\n\n"
           f"Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>\n")
    p = subprocess.run(["git", "commit", "-q", "-F", "-"], cwd=wt, input=msg, text=True, capture_output=True)
    if p.returncode:
        raise RuntimeError(f"commit failed: {p.stderr}")
    gh_push(wt, f"inkling/{slug}")
    pr_body = (f"**Draft opened automatically by the Inkling queue.** Written by Inkling 2 Mini, a local model, "
               f"in an isolated worktree with no network or shell access. Nobody has reviewed it yet.\n\n"
               f"Scope: `{scope}`" + (" (the queue verified that every changed line is inside test code)" if scope == "tests" else "")
               + f". Base: `{base}`.\n\n## Inkling's notes\n\n{notes}\n\n## Gate (macOS, offline, sandboxed)\n\n```\n{gate[:3500]}\n```\n\n"
               f"Linux and Windows are left to CI.\n\n🤖 Generated with [Claude Code](https://claude.com/claude-code)\n")
    body_file = Q / f".pr-{slug}.md"
    body_file.write_text(pr_body)
    pr = sh(["gh", "pr", "create", "--repo", GH_REPO, "--draft", "--base", base, "--head", f"inkling/{slug}",
             "--title", meta["title"], "--body-file", str(body_file)])
    body_file.unlink(missing_ok=True)
    if pr.returncode:
        log(f"Leviathan {slug}: pushed, but PR creation failed: {pr.stderr.strip()[-400:]}")
        brief_path.rename(LEV / "failed" / brief_path.name)
        return
    log(f"Leviathan {slug}: draft PR {pr.stdout.strip()}")
    (LEV / "done" / brief_path.name).write_text(brief_path.read_text() + f"\n<!-- PR: {pr.stdout.strip()} -->\n")
    brief_path.unlink()


# ---------------- backlog generation ----------------
TEST_BRIEF = """---
slug: tests-{slug}
title: Test {short} edge cases and invariants
scope: tests
---
# Inkling job: unit tests for `{path}`

If anything is unclear or a bad fit, say so in .inkling/NOTES.md and stop; that is a useful result too.

## Task
`{path}` has {lines} lines and {tests} unit test(s). Add focused unit tests to its existing `#[cfg(test)]` module
(create one at the end of the file if there is none) that pin down its current public behaviour: normal cases,
edge cases (empty, zero, minimum and maximum values, out-of-range inputs where the API accepts them), and
invariants the code clearly intends (no NaN or infinity out of DSP paths, outputs within documented ranges,
determinism for the same inputs, state reset behaviour).

## Rules
- Tests only. Do not change any non-test code. If you believe the code has a bug, do not fix it: write the test
  that shows it, mark it `#[ignore = "possible bug: ..."]`, and describe it in NOTES.md.
- The crate may be `#![no_std]`; tests may use `std` only inside `#[cfg(test)]`, like the crate's existing tests.
- Keep tests fast (well under a second each) and deterministic. Name each test by the behaviour it checks.
- The gate (run_check) must pass with zero warnings.
"""


def generate_test_brief():
    sh(["git", "-C", str(REPO), "fetch", "-q", "origin"])
    files = sh(["git", "-C", str(REPO), "ls-tree", "-r", "--name-only", "origin/main", "crates/"]).stdout.split()
    cands = []
    for f in files:
        if not f.endswith(".rs") or not re.match(r"crates/leviathan-(core|dsp|gpu)/src/", f) or f.endswith("lib.rs"):
            continue
        src = sh(["git", "-C", str(REPO), "show", f"origin/main:{f}"]).stdout
        lines = src.count("\n")
        if lines < 60:
            continue
        tests = src.count("#[test]")
        # Serde impls can only be tested through a format crate; skip them when the crate has none
        # (Inkling cannot add dependencies), or the job just loops looking for one.
        if "use serde" in src:
            manifest = sh(["git", "-C", str(REPO), "show", f"origin/main:{'/'.join(f.split('/')[:2])}/Cargo.toml"]).stdout
            if not re.search(r"serde_json|ron|bincode|postcard|toml", manifest):
                continue
        stem = Path(f).stem.replace("_", "-")
        crate = f.split("/")[1].replace("leviathan-", "")
        slug = f"{crate}-{stem}"
        if branch_exists(f"tests-{slug}") or any((LEV / d / f"tests-{slug}.md").exists() for d in ("done", "failed")):
            continue
        cands.append((tests / lines, f, lines, tests, slug))
    if not cands:
        return None
    cands.sort()
    _, f, lines, tests, slug = cands[0]
    out = LEV / "pending" / f"tests-{slug}.md"
    out.write_text(TEST_BRIEF.format(slug=slug, short=f"{Path(f).stem}", path=f, lines=lines, tests=tests))
    log(f"Generated backlog brief {out.name} ({f}: {tests} tests in {lines} lines)")
    return out


# ---------------- main loop ----------------
def main():
    log("queue started")
    while True:
        try:
            if (Q / "PAUSE").exists():
                set_state("Paused (remove queue/PAUSE to resume).")
                time.sleep(60)
                continue
            prs = open_inkling_prs()
            if prs is None:
                set_state("Waiting: could not reach GitHub to count open Inkling PRs.")
                time.sleep(IDLE_SLEEP)
                continue
            if len(prs) >= MAX_OPEN_PRS:
                set_state(f"Waiting for review: {len(prs)} Inkling PRs open (limit {MAX_OPEN_PRS}): "
                          + ", ".join(f"#{p['number']}" for p in prs))
                time.sleep(IDLE_SLEEP)
                continue
            pending = sorted((LEV / "pending").glob("*.md"))
            if not pending:
                if not generate_test_brief():
                    set_state("Idle: no Leviathan backlog, nothing left to generate.")
                    time.sleep(IDLE_SLEEP)
                continue
            run_leviathan(pending[0])
        except Exception as e:
            log(f"ERROR {type(e).__name__}: {e}\n{traceback.format_exc()}")
            time.sleep(120)


if __name__ == "__main__":
    sys.exit(main())
