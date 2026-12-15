"""Render from a checkout into a fresh output directory."""

from pathlib import Path
import shutil
import subprocess
import sys
import tempfile


def main():
    if len(sys.argv) != 2:
        raise SystemExit("Usage: python tools/yaman_petwo/render.py OUTPUT_DIRECTORY")
    scripts = Path(__file__).resolve().parent
    output = Path(sys.argv[1]).resolve()
    output.mkdir(parents=True, exist_ok=False)
    with tempfile.TemporaryDirectory(dir=output) as tmp:
        work = Path(tmp)
        with (work / "banks").open("wb") as banks, (work / "events").open(
            "wb"
        ) as events:
            try:
                subprocess.run(
                    [
                        "cargo",
                        "run",
                        "-q",
                        "-p",
                        "leviathan-dsp",
                        "--example",
                        "yaman_petwo",
                    ],
                    cwd=scripts.parents[1],
                    stdout=banks,
                    stderr=events,
                    check=True,
                )
            except subprocess.CalledProcessError:
                events.flush()
                print((work / "events").read_text(), file=sys.stderr)
                raise
        for script in ("drum.py", "mix.py"):
            subprocess.run([sys.executable, scripts / script], cwd=work, check=True)
        for name in (
            "Yaman-Petwo.mid",
            "Yaman-Petwo.mp3",
            "Yaman-Petwo.flac",
            "Strokes.csv",
        ):
            shutil.move(work / name, output / name)


if __name__ == "__main__":
    main()
