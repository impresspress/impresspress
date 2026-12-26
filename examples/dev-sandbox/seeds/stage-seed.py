#!/usr/bin/env python3
"""Stage a seed where a sandbox's impresspress.toml looks for one: DIR/seed/,
which `[[assets.overlay]]` puts on the bundle, and DIR/boot-title.txt, which
`[app] title_file` names. Both are build outputs and are written anew.

Usage: seeds/stage-seed.py [--seeds-dir DIR] <name> <sandbox directory>

The overlay takes no parameters and the CLI has no environment substitution
for it, so choosing a seed means staging it under the one name the overlay
knows. Only what the manifest describes is staged: a seed's directory may
carry source files (a vendor pin, say) that are not bundle content.

llms.txt is generated and not copied: seedlib builds it from the preamble and
the seed's guide, exactly as it hashed it for the manifest. It is staged at
seed/llms.txt, which a bundle then carries twice (impresspress.toml): at
/seed/llms.txt, where the importer fetches and verifies it like the guide, and
at /llms.txt, where the static host answers a reader that has no service
worker. A seed with no sandbox block has none, and the overlay of it then fails
the build, which is right: the deployment is the sandbox.

The boot page's title is the seed's (sandbox.json). It is staged beside seed/
and not inside it, because it is the boot page's and not a file anything
fetches.
"""
import pathlib
import shutil
import sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import seedlib  # noqa: E402


def stage(seed: pathlib.Path, sandbox: pathlib.Path) -> None:
    llms = seedlib.staged_llms(seed)
    title = seedlib.boot_title(seed)
    staged = sandbox / "seed"
    title_file = sandbox / "boot-title.txt"
    if not sandbox.is_dir():
        raise seedlib.SeedError(f"{sandbox}: no such directory")
    # Only what a build left there is removed, and never what a link leads to.
    if staged.is_symlink() or (staged.exists() and not staged.is_dir()):
        raise seedlib.SeedError(f"{staged}: is a link or a file; remove it, the build writes a directory there")
    if staged.exists():
        shutil.rmtree(staged)
    title_file.unlink(missing_ok=True)
    staged.mkdir()
    shutil.copyfile(seed / "manifest.json", staged / "manifest.json")
    shutil.copytree(seed / "site", staged / "site")
    # The manifest names the guide when the seed carries a sandbox block; one
    # that has no such file fails check-seeds.py.
    if (seed / seedlib.GUIDE_PATH).is_file():
        shutil.copyfile(seed / seedlib.GUIDE_PATH, staged / seedlib.GUIDE_PATH)
    if llms is not None:
        (staged / seedlib.LLMS_PATH).write_bytes(llms)
    if title is not None:
        title_file.write_text(title + "\n", encoding="utf-8")


def main() -> None:
    parser = seedlib.argument_parser(__doc__)
    parser.add_argument("name", help="the seed")
    parser.add_argument("sandbox", type=pathlib.Path, help="the sandbox's directory")
    args = parser.parse_args()
    try:
        seed = seedlib.seed_dir(args.name, args.seeds_dir)
        if not (seed / "manifest.json").is_file():
            there = [p.name for p in seedlib.seed_dirs(args.seeds_dir) if (p / "manifest.json").is_file()]
            raise SystemExit(
                f"no seed named {args.name!r} under {args.seeds_dir}/ — available: "
                f"{' '.join(there) or '(none)'}"
            )
        stage(seed, args.sandbox)
    except seedlib.SeedError as e:
        raise SystemExit(str(e))


if __name__ == "__main__":
    main()
