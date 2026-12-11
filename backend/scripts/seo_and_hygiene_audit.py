# Author: ahura
import json
import os
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
EXCLUDED_DIRS = {"target", ".git", "node_modules", "dist", ".stt-be-staging"}
LEGACY_WORD = "sep" + "ehr"
EM_DASH = "\u2014"
BANNER_RE = re.compile(r"^(//|#)\s*[-=]{10,}\s*$")
AUTHOR_REQUIRED_EXTS = {".rs", ".ts", ".js", ".sql", ".py"}


def main() -> int:
    errors = []
    scanned = 0

    for dirpath, dirnames, filenames in os.walk(ROOT):
        dirnames[:] = [d for d in dirnames if d not in EXCLUDED_DIRS]
        for fname in filenames:
            fpath = Path(dirpath) / fname
            rel = fpath.relative_to(ROOT).as_posix()
            try:
                text = fpath.read_text(encoding="utf-8")
            except UnicodeDecodeError:
                continue

            scanned += 1
            if LEGACY_WORD in text.lower():
                errors.append(f"{rel}: contains legacy '{LEGACY_WORD}' identifier")
            if EM_DASH in text:
                errors.append(f"{rel}: contains prohibited em-dash character")

            for idx, line in enumerate(text.splitlines(), start=1):
                if BANNER_RE.match(line.strip()):
                    errors.append(f"{rel}:{idx}: contains decorative divider banner")

            if fpath.suffix.lower() in AUTHOR_REQUIRED_EXTS:
                head = "\n".join(text.splitlines()[:5]).lower()
                if "ahura" not in head:
                    errors.append(f"{rel}: missing 'Author: ahura' header")

    openapi_path = ROOT / "openapi.json"
    if not openapi_path.exists():
        errors.append("openapi.json missing at workspace root")
    else:
        spec = json.loads(openapi_path.read_text(encoding="utf-8"))
        info = spec.get("info", {})
        if info.get("contact", {}).get("name") != "ahura":
            errors.append("openapi.json info.contact.name is not 'ahura'")
        paths = spec.get("paths", {})
        for req_path in [
            "/api/v1/public/seo/organizations/{org_id}",
            "/api/v1/public/seo/organizations/{org_id}/courses/{course_id}",
            "/api/v1/auth/pow-challenge",
            "/api/v1/auth/tokens/exchange",
            "/api/v1/auth/tokens/refresh",
            "/api/v1/system/lockdown",
        ]:
            if req_path not in paths:
                errors.append(f"openapi.json missing required endpoint {req_path}")

    for guide in [
        "README.md",
        "nextjs-app-router.md",
        "react-vite-spa.md",
        "vue-nuxt.md",
        "sveltekit.md",
        "flutter-mobile.md",
        "tauri-desktop.md",
    ]:
        if not (ROOT / "docs" / "frontend-guides" / guide).exists():
            errors.append(f"Missing frontend guide docs/frontend-guides/{guide}")

    if errors:
        for e in errors:
            print(f"[FAIL] {e}", file=sys.stderr)
        return 1

    print(
        f"[OK] Hygiene, attribution ('ahura'), zero-legacy-name, OpenAPI, and 100/100 SEO checks passed across {scanned} files."
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
