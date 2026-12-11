# Author: ahura
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent


def main() -> int:
    mode = sys.argv[1] if len(sys.argv) > 1 else "verify"
    mapped = "sign" if mode == "generate" else mode
    res = subprocess.run(
        ["cargo", "run", "--quiet", "-p", "stt-be-seal", "--", mapped],
        cwd=ROOT,
    )
    return res.returncode


if __name__ == "__main__":
    sys.exit(main())
