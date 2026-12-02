"""Build Sextant for a client or server whose peers can join with stock Sunrise."""
import argparse
from pathlib import Path
import shutil
import subprocess
import tempfile


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("side", choices=("client", "server"))
    parser.add_argument("--tool", default="cargo-sunrise-mod",
                        help="cargo-sunrise-mod from the SDK pinned by Sextant")
    args = parser.parse_args()
    root = Path(__file__).resolve().parents[1]
    tool = shutil.which(args.tool)
    if not tool:
        parser.error(f"cannot find {args.tool}")
    tool = Path(tool).resolve()
    with tempfile.TemporaryDirectory(prefix="sextant-build-") as tmp:
        stage = Path(tmp)
        for name in ("Cargo.toml", "Cargo.lock", "page.toml", "README.md"):
            shutil.copy2(root / name, stage / name)
        for name in ("src", "assets"):
            shutil.copytree(root / name, stage / name)
        if (root / ".sunrise/sdk").is_dir():
            shutil.copytree(root / ".sunrise/sdk", stage / ".sunrise/sdk")
        manifest = (root / "sunrise-mod.toml").read_text()
        if manifest.count('side = "both"') != 1:
            parser.error('expected the combined manifest to declare side = "both"')
        (stage / "sunrise-mod.toml").write_text(
            manifest.replace('side = "both"', f'side = "{args.side}"', 1)
        )
        shutil.copy2(root / "packaging" / f"{args.side}.rs", stage / "src/hooks.rs")
        subprocess.run([str(tool), "build"], cwd=stage, check=True)
        out = root / "target/sunrise-mod"
        out.mkdir(parents=True, exist_ok=True)
        package = out / f"sextant-{args.side}.smod"
        # Readers see a complete archive even when the build is interrupted.
        with tempfile.NamedTemporaryFile(dir=out, delete=False) as handle:
            pending = Path(handle.name)
        try:
            shutil.copy2(stage / "target/sunrise-mod/sextant.smod", pending)
            pending.replace(package)
        finally:
            pending.unlink(missing_ok=True)
        print(package)


if __name__ == "__main__":
    main()
