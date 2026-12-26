#!/usr/bin/env python3
"""What check-seeds.py says about a seed, and that the seed commands work in
the seeds directory they are told.

The boot title is the one piece of a seed's `sandbox.json` that no manifest
carries, so nothing downstream of the check would notice it missing: the
build would fail late, or two seeds would ship boot pages nobody can tell
apart. These run the check's own functions over copies of the real seeds.

Usage: python3 -m unittest discover -s examples/dev-sandbox/seeds -p 'test_*.py'
"""
import contextlib
import importlib.util
import io
import json
import pathlib
import shlex
import shutil
import subprocess
import sys
import tempfile
import unittest

SEEDS = pathlib.Path(__file__).resolve().parent
sys.path.insert(0, str(SEEDS))
import seedlib  # noqa: E402

_spec = importlib.util.spec_from_file_location("check_seeds", SEEDS / "check-seeds.py")
check_seeds = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(check_seeds)


def check(seeds: list) -> list:
    """`check_seeds.check` without its per-seed progress lines."""
    with contextlib.redirect_stderr(io.StringIO()):
        return check_seeds.check(seeds)


def seeds_directory(test: unittest.TestCase) -> pathlib.Path:
    """An empty directory for seeds, with the preamble their llms.txt opens with."""
    tmp = pathlib.Path(tempfile.mkdtemp())
    test.addCleanup(shutil.rmtree, tmp)
    shutil.copy(SEEDS / seedlib.LLMS_PREAMBLE, tmp)
    return tmp


class BootTitle(unittest.TestCase):
    def setUp(self):
        self.tmp = seeds_directory(self)

    def copy(self, name: str, as_name: str = None) -> pathlib.Path:
        target = self.tmp / (as_name or name)
        shutil.copytree(SEEDS / name, target)
        return target

    def edit(self, seed: pathlib.Path, change) -> None:
        path = seed / "sandbox.json"
        sandbox = json.loads(path.read_text(encoding="utf-8"))
        change(sandbox)
        path.write_text(json.dumps(sandbox, indent=2) + "\n", encoding="utf-8")

    def test_the_committed_seeds_pass_and_each_names_itself(self):
        seeds = seedlib.seed_dirs()
        self.assertEqual(check(seeds), [])
        titles = [seedlib.boot_title(seed) for seed in seeds]
        self.assertNotIn(None, titles)
        self.assertEqual(len(set(titles)), len(titles), titles)

    def test_a_copy_of_a_committed_seed_passes(self):
        # The baseline for every refusal below: the copy itself is clean.
        self.assertEqual(check([self.copy("bootstrap")]), [])

    def test_a_seed_with_no_title_is_refused(self):
        seed = self.copy("bootstrap")
        self.edit(seed, lambda sandbox: sandbox.pop("title"))
        problems = check([seed])
        self.assertEqual(len(problems), 1, problems)
        self.assertIn("sandbox.json", problems[0])
        self.assertIn("title", problems[0])

    def test_a_title_that_is_not_one_line_of_text_is_refused(self):
        for bad in ["", "  ", " padded", "padded ", "two\nlines", "tab\there", 7, None, "x" * 121]:
            with self.subTest(title=bad):
                seed = self.copy("bootstrap", f"case-{abs(hash(repr(bad)))}")
                self.edit(seed, lambda sandbox: sandbox.__setitem__("title", bad))
                problems = check([seed])
                self.assertEqual(len(problems), 1, problems)
                self.assertIn("title", problems[0])

    def test_two_seeds_with_one_title_are_refused(self):
        # What the sandboxes shipped with before each seed named itself: a
        # second seed made from the first, title and all.
        blank = self.copy("blank")
        bootstrap = self.copy("bootstrap")
        self.edit(bootstrap, lambda sandbox: sandbox.__setitem__("title", seedlib.boot_title(blank)))
        problems = check([blank, bootstrap])
        self.assertEqual(len(problems), 1, problems)
        self.assertIn("blank, bootstrap: share the title", problems[0])

    def test_the_title_is_read_from_sandbox_json_and_nowhere_else(self):
        # A retitled seed is still a clean seed — no manifest or generated
        # file restates the title — and what the build stages follows it.
        seed = self.copy("bootstrap")
        self.edit(seed, lambda sandbox: sandbox.__setitem__("title", "Another title"))
        self.assertEqual(check([seed]), [])
        self.assertEqual(seedlib.boot_title(seed), "Another title")


class LlmsText(unittest.TestCase):
    """The generated llms.txt is plain ASCII.

    A static host serves `/llms.txt` as `text/plain` with no charset —
    Cloudflare's asset server and `python3 -m http.server` both do — and a
    browser opening that address decodes such a document in its locale's
    legacy encoding, not UTF-8. A dash written as U+2014 then reaches a
    reader who navigates there (rather than fetching it) as `â€"`. ASCII
    reads the same under every decoding, on every host.
    """

    def setUp(self):
        self.tmp = seeds_directory(self)

    def test_the_committed_seeds_generate_ascii(self):
        for seed in seedlib.seed_dirs():
            with self.subTest(seed=seed.name):
                text = seedlib.staged_llms(seed)
                self.assertIsNotNone(text)
                self.assertTrue(text.isascii())

    def test_a_guide_that_is_not_ascii_is_refused_with_its_line(self):
        seed = self.tmp / "bootstrap"
        shutil.copytree(SEEDS / "bootstrap", seed)
        guide = seed / seedlib.GUIDE_PATH
        lines = guide.read_text(encoding="utf-8").splitlines(keepends=True)
        lines.insert(2, "Prices are shown in \u00a5.\n")
        guide.write_text("".join(lines), encoding="utf-8")
        problems = check([seed])
        self.assertEqual(len(problems), 1, problems)
        self.assertIn(f"{guide}:3", problems[0])
        self.assertIn("U+00A5", problems[0])
        self.assertIn("ASCII", problems[0])


class SeedsDirectory(unittest.TestCase):
    """`--seeds-dir`: a sandbox elsewhere keeps its seeds, and what its llms.txt
    opens with, in a directory of its own."""

    def setUp(self):
        self.tmp = seeds_directory(self)
        shutil.copytree(SEEDS / "blank", self.tmp / "other")

    def run_command(self, script: str, *args) -> subprocess.CompletedProcess:
        return subprocess.run(
            [sys.executable, "-B", SEEDS / script, "--seeds-dir", self.tmp, *args],
            capture_output=True,
            text=True,
        )

    def test_the_preamble_is_the_one_beside_the_seed(self):
        preamble = self.tmp / seedlib.LLMS_PREAMBLE
        preamble.write_text("# Another sandbox, from {template}\n", encoding="utf-8")
        text = seedlib.staged_llms(self.tmp / "other").decode()
        self.assertTrue(text.startswith("# Another sandbox, from blank\n"), text[:80])
        # The manifest says what the file was before.
        checked = self.run_command("check-seeds.py")
        self.assertNotEqual(checked.returncode, 0)
        self.assertIn("other: sandbox.llms", checked.stderr)

    def test_a_manifest_is_written_and_checked_there(self):
        (self.tmp / "other" / "site" / "new.html").write_text("<p>New</p>\n", encoding="utf-8")
        checked = self.run_command("check-seeds.py")
        self.assertNotEqual(checked.returncode, 0)
        self.assertIn("site/new.html", checked.stderr)
        # The fix it names is for this directory.
        self.assertIn(f"seeds/write-manifest.py --seeds-dir {self.tmp}", checked.stderr)
        self.assertEqual(self.run_command("write-manifest.py", "other").returncode, 0)
        self.assertEqual(self.run_command("check-seeds.py").returncode, 0)

    def test_a_seed_is_staged_anew_from_there(self):
        sandbox = self.tmp / "sandbox"
        (sandbox / "seed").mkdir(parents=True)
        (sandbox / "seed" / "old.txt").write_text("from an earlier build", encoding="utf-8")
        staged = self.run_command("stage-seed.py", "other", sandbox)
        self.assertEqual(staged.returncode, 0, staged.stderr)
        seed = self.tmp / "other"
        files = {p.relative_to(sandbox).as_posix() for p in sandbox.rglob("*") if p.is_file()}
        site = {f"seed/{p.relative_to(seed).as_posix()}" for p in (seed / "site").rglob("*") if p.is_file()}
        self.assertEqual(
            files, site | {"seed/manifest.json", "seed/guide.md", "seed/llms.txt", "boot-title.txt"}
        )
        self.assertEqual((sandbox / "seed" / "llms.txt").read_bytes(), seedlib.staged_llms(seed))
        self.assertEqual(
            (sandbox / "boot-title.txt").read_text(encoding="utf-8"), seedlib.boot_title(seed) + "\n"
        )

    def test_a_seed_that_is_not_there_is_named_with_those_that_are(self):
        staged = self.run_command("stage-seed.py", "missing", self.tmp)
        self.assertNotEqual(staged.returncode, 0)
        self.assertIn("no seed named 'missing'", staged.stderr)
        self.assertIn("available: other", staged.stderr)

    def assert_one_sentence(self, ran: subprocess.CompletedProcess, *parts) -> None:
        self.assertNotEqual(ran.returncode, 0)
        self.assertEqual(len(ran.stderr.splitlines()), 1, ran.stderr)
        for part in parts:
            self.assertIn(part, ran.stderr)

    def test_a_seeds_directory_that_is_not_there_is_named(self):
        self.tmp = self.tmp / "gone"
        for script, *args in [("check-seeds.py",), ("write-manifest.py", "other"), ("stage-seed.py", "other", SEEDS)]:
            with self.subTest(script=script):
                self.assert_one_sentence(self.run_command(script, *args), str(self.tmp), "no such")

    def test_a_seed_is_staged_over_a_directory_only(self):
        sandbox = self.tmp / "sandbox"
        elsewhere = self.tmp / "elsewhere"
        self.assert_one_sentence(self.run_command("stage-seed.py", "other", sandbox), str(sandbox), "no such")
        sandbox.mkdir()
        elsewhere.mkdir()
        (elsewhere / "kept.txt").write_text("kept", encoding="utf-8")
        (sandbox / "seed").symlink_to(elsewhere)
        self.assert_one_sentence(self.run_command("stage-seed.py", "other", sandbox), str(sandbox / "seed"), "link")
        self.assertTrue((elsewhere / "kept.txt").is_file())

    def test_a_command_with_a_space_in_its_path_can_be_pasted(self):
        spaced = self.tmp / "my seeds"
        self.assertEqual(
            shlex.split(seedlib.command("write-manifest.py", spaced, "other")),
            ["seeds/write-manifest.py", "--seeds-dir", str(spaced), "other"],
        )


if __name__ == "__main__":
    unittest.main()
