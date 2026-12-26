#!/usr/bin/env python3
"""Write seeds/<name>/manifest.json from seeds/<name>/site/** and, when the
seed has them, seeds/<name>/sandbox.json and seeds/<name>/guide.md — plus
seeds/llms-preamble.md, which every such seed's llms.txt opens with.

Usage: seeds/write-manifest.py [--seeds-dir DIR] <name>

Run it after every edit under site/, to sandbox.json or to guide.md, and
commit the result — and for EVERY seed after an edit to llms-preamble.md;
`build.sh --check` (seeds/check-seeds.py) fails on a manifest that does not
match its tree.
"""
import pathlib
import sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import seedlib  # noqa: E402


def main() -> None:
    parser = seedlib.argument_parser(__doc__)
    parser.add_argument("name", help="the seed")
    args = parser.parse_args()
    try:
        seed = seedlib.seed_dir(args.name, args.seeds_dir)
        if not seed.is_dir():
            raise SystemExit(f"{seed}: no such seed")
        manifest = seedlib.build_manifest(seed)
    except seedlib.SeedError as e:
        raise SystemExit(str(e))
    (seed / "manifest.json").write_text(seedlib.render(manifest))
    print(f"{seed / 'manifest.json'}: {len(manifest['site'])} site file(s)", file=sys.stderr)


if __name__ == "__main__":
    main()
