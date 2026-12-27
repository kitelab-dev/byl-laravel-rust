import json
import os
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest import mock

import release

CARGO = """[package]
name = "laravel-byl"
version = "0.3.0"
rust-version = "1.99"

[dependencies]
laravel-rust = { version = "0.7", default-features = false }
hex = "0.4"

[dev-dependencies]
laravel-byl = { path = ".", features = ["testing"] }
laravel-rust = { version = "0.7", features = ["database-sqlite"] }
"""
README = 'laravel-byl = "0.3"\nlaravel-byl = { version = "0.3", features = ["testing"] }\n'
CHANGELOG = "# Changelog\n\n## 0.3.0\n\n- Requires `laravel-rust` 0.7.\n"


def framework(*versions, yanked=()):
    return [{"vers": version, "yanked": version in yanked} for version in versions]


def crate(**versions):
    """crate(v0_3_0="0.7") is laravel-byl 0.3.0 requiring laravel-rust 0.7."""
    return [{"vers": name[1:].replace("_", "."), "deps": [{"name": "laravel-rust", "req": f"^{required}"}]}
            for name, required in versions.items()]


PUBLISHED = crate(v0_1_0="0.3", v0_2_0="0.4", v0_3_0="0.7")


class Decide(unittest.TestCase):
    def decide(self, index, version="0.3.0", required="0.7", published=PUBLISHED):
        manifest = {"package": {"version": version}, "dependencies": {"laravel-rust": {"version": required}}}
        return release.decide(manifest, index, published)[:3]

    def test_nothing_new(self):
        self.assertEqual("none", self.decide(framework("0.6.0", "0.7.0"))[0])

    def test_a_new_patch_is_covered(self):
        self.assertEqual("none", self.decide(framework("0.7.0", "0.7.1"))[0])

    def test_a_new_minor(self):
        self.assertEqual(("upgrade", (0, 4, 0), (0, 8)), self.decide(framework("0.7.0", "0.8.0")))

    def test_the_newest_is_found_by_number_not_by_text_or_order(self):
        self.assertEqual(("upgrade", (0, 4, 0), (0, 10)), self.decide(framework("0.10.0", "0.9.1", "0.7.2")))

    def test_a_first_major(self):
        self.assertEqual(("upgrade", (0, 4, 0), (1,)), self.decide(framework("0.7.0", "1.2.0")))
        self.assertEqual("none", self.decide(framework("1.2.0"), required="1", published=crate(v0_3_0="1"))[0])

    def test_pre_releases_and_strange_versions_are_ignored(self):
        self.assertEqual("none", self.decide(framework("0.7.0", "0.8.0-beta.1", "0.9.0; echo hi", "0.9.0\n"))[0])

    def test_yanked_versions_are_ignored(self):
        self.assertEqual("none", self.decide(framework("0.7.0", "0.8.0", yanked=["0.8.0"]))[0])

    def test_a_yank_after_the_update_does_not_go_back(self):
        index = framework("0.7.0", "0.8.0", yanked=["0.8.0"])
        self.assertEqual("none", self.decide(index, "0.4.0", "0.8", PUBLISHED + crate(v0_4_0="0.8"))[0])

    def test_merged_but_not_published(self):
        self.assertEqual(("resume", (0, 4, 0), (0, 8)), self.decide(framework("0.8.0"), "0.4.0", "0.8"))

    def test_an_unfinished_release_comes_before_the_next_update(self):
        self.assertEqual(("resume", (0, 4, 0), (0, 8)), self.decide(framework("0.8.0", "0.9.0"), "0.4.0", "0.8"))

    def test_an_unfinished_release_is_dropped_when_its_laravel_rust_is_yanked(self):
        index = framework("0.7.0", "0.8.0", yanked=["0.8.0"])
        self.assertEqual("none", self.decide(index, "0.4.0", "0.8")[0])
        self.assertEqual(("upgrade", (0, 5, 0), (0, 9)), self.decide(index + framework("0.9.0"), "0.4.0", "0.8"))

    def test_a_version_set_by_hand_waits_for_its_tag(self):
        self.assertEqual("none", self.decide(framework("0.7.0"), "0.3.1")[0])

    def test_the_new_version_is_above_every_published_one(self):
        published = PUBLISHED + crate(v0_4_0="0.7")
        self.assertEqual(("upgrade", (0, 5, 0), (0, 8)), self.decide(framework("0.8.0"), published=published))

    def test_requirements_that_differ_stop_the_run(self):
        with self.assertRaises(SystemExit):
            release.manifest_requirement({"dependencies": {"laravel-rust": {"version": "0.7"}},
                                          "dev-dependencies": {"laravel-rust": {"version": "0.6"}}})
        with self.assertRaises(SystemExit):
            release.requirement([">=0.7, <0.9"])


class Runs(unittest.TestCase):
    """Whole runs against a local remote, with crates.io, cargo and gh replaced."""

    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.addCleanup(os.chdir, os.getcwd())
        self.folder = Path(folder.name)
        os.chdir(self.folder)
        self.git("init", "--quiet", "--bare", "--initial-branch=main", "remote")
        self.git("clone", "--quiet", "remote", "person")
        os.chdir("person")
        for path, text in {"Cargo.toml": CARGO, "README.md": README, "CHANGELOG.md": CHANGELOG, "Cargo.lock": ""}.items():
            Path(path).write_text(text)
        self.commit("Start")
        self.git("push", "--quiet", "origin", "HEAD:main")

        self.framework, self.crate = framework("0.7.0", "0.8.0"), PUBLISHED
        self.pulls, self.gh_writes = [], []
        self.runs = 0
        for patch in (mock.patch.object(release, "index", lambda name: {"laravel-rust": self.framework}.get(name, self.crate)),
                      mock.patch.object(release, "failure", lambda: ("Run cargo test", "it broke")),
                      mock.patch.object(release, "run", self.fake_gh(release.run)),
                      mock.patch.object(release.subprocess, "run", self.fake_cargo(subprocess.run)),
                      mock.patch("builtins.print")):
            patch.start()
            self.addCleanup(patch.stop)

    def git(self, *arguments):
        identity = ["-c", "user.name=Person", "-c", "user.email=person@example.com"]
        return subprocess.run(["git", *identity, *arguments], check=True, capture_output=True, text=True).stdout.strip()

    def commit(self, message):
        self.git("add", "--all")
        self.git("commit", "--quiet", "--allow-empty", "--message", message)
        return self.git("rev-parse", "HEAD")

    def fake_gh(self, real):
        def run(*command, **options):
            if command[0] != "gh":
                return real(*command, **options)
            if command[1:3] == ("pr", "list"):
                return json.dumps(self.pulls)
            self.gh_writes.append(command[1:3])
            return ""
        return run

    def fake_cargo(self, real):
        def run(command, **options):
            if command[0] == "cargo":
                return Path("Cargo.lock").write_text(Path("Cargo.toml").read_text())
            return real(command, **options)
        return run

    def remote(self, ref):
        return self.git("--git-dir", str(self.folder / "remote"), "for-each-ref", "--format=%(objectname)", ref)

    def job(self, step, ref="refs/heads/main", **env):
        """One job on a fresh checkout; returns its outputs."""
        self.runs += 1
        os.chdir(self.folder)
        self.git("clone", "--quiet", "remote", f"run{self.runs}")
        os.chdir(f"run{self.runs}")
        outputs = self.folder / f"outputs{self.runs}"
        outputs.touch()
        env |= {"GITHUB_OUTPUT": str(outputs), "GITHUB_REF": ref, "GITHUB_SERVER_URL": "https://github.com",
                "GITHUB_REPOSITORY": "owner/repo", "GITHUB_RUN_ID": "1"}
        with mock.patch.dict(os.environ, env):
            os.environ.pop("GITHUB_REF_TYPE", None)
            step()
        return dict(line.split("=", 1) for line in outputs.read_text().splitlines())

    def prepare(self, **options):
        return self.job(release.prepare, **options)

    def land(self, outputs):
        self.job(release.land, ACTION=outputs["action"], SHA=outputs["sha"], TAG=outputs["tag"])

    def report(self, outputs):
        self.job(release.report, SHA=outputs["sha"], TAG=outputs["tag"])

    def pull(self, state, head, **changes):
        return {"number": 9, "title": "Require laravel-rust 0.8", "state": state, "headRefOid": head,
                "isCrossRepository": False} | changes

    def test_an_update_that_passes(self):
        main = self.remote("refs/heads/main")
        outputs = self.prepare()
        self.assertEqual(("upgrade", "v0.4.0"), (outputs["action"], outputs["tag"]))
        self.assertEqual(outputs["sha"], self.remote(f"refs/heads/{release.BRANCH}"))
        self.assertEqual(main, self.remote("refs/heads/main"))
        self.assertEqual("", self.remote("refs/tags/v0.4.0"))

        cargo = CARGO.replace('version = "0.3.0"', 'version = "0.4.0"').replace('version = "0.7"', 'version = "0.8"')
        self.assertEqual(cargo, Path("Cargo.toml").read_text())
        self.assertEqual(README.replace("0.3", "0.4"), Path("README.md").read_text())
        self.assertEqual("# Changelog\n\n## 0.4.0\n\n- Requires `laravel-rust` 0.8.\n" + CHANGELOG[len("# Changelog\n"):],
                         Path("CHANGELOG.md").read_text())

        self.land(outputs)
        self.assertEqual(outputs["sha"], self.remote("refs/heads/main"))
        self.assertEqual(outputs["sha"], self.remote("refs/tags/v0.4.0"))

    def test_nothing_new_changes_nothing(self):
        self.framework = framework("0.7.0", "0.7.4")
        self.assertEqual({}, self.prepare())
        self.assertEqual("", self.remote(f"refs/heads/{release.BRANCH}"))

    def test_another_branch_never_pushes(self):
        self.assertEqual({}, self.prepare(ref="refs/heads/feature"))
        self.assertEqual("", self.remote(f"refs/heads/{release.BRANCH}"))

    def test_a_dry_run_has_its_own_branch(self):
        first = self.prepare()
        self.framework = framework("0.9.0")
        dry = self.prepare(DRY_RUN="true")
        self.assertEqual(first["sha"], self.remote(f"refs/heads/{release.BRANCH}"))
        self.assertEqual(dry["sha"], self.remote(f"refs/heads/{release.BRANCH}-dry-run"))

    def test_an_amended_update_is_a_persons_work(self):
        self.prepare()
        os.chdir(self.folder / "person")
        self.git("fetch", "--quiet")
        self.git("checkout", "--quiet", release.BRANCH)
        self.git("commit", "--quiet", "--amend", "--allow-empty", "--message", "Fixed")
        fix = self.git("rev-parse", "HEAD")
        self.git("push", "--quiet", "--force")
        self.assertEqual({}, self.prepare())
        self.assertEqual(fix, self.remote(f"refs/heads/{release.BRANCH}"))

    def test_failing_checks_use_one_pull_request(self):
        first = self.prepare()
        self.report(first)
        self.pulls = [self.pull("OPEN", first["sha"])]
        second = self.prepare()
        self.report(second)
        self.assertEqual([("pr", "create"), ("pr", "edit")], self.gh_writes)
        self.assertEqual(first["sha"], second["sha"])

    def test_a_closed_pull_request_is_not_opened_again_until_the_next_version(self):
        outputs = self.prepare()
        self.pulls = [self.pull("CLOSED", outputs["sha"])]
        self.report(outputs)
        self.assertEqual([], self.gh_writes)
        self.framework = framework("0.9.0")
        self.report(self.prepare())
        self.assertEqual([("pr", "create")], self.gh_writes)

    def test_a_pull_request_of_a_fork_is_not_ours(self):
        outputs = self.prepare()
        self.pulls = [self.pull("OPEN", "1" * 40, isCrossRepository=True)]
        self.report(outputs)
        self.assertEqual([("pr", "create")], self.gh_writes)

    def test_a_persons_fix_is_left_alone_then_published_once_merged(self):
        self.prepare()
        os.chdir(self.folder / "person")
        self.git("fetch", "--quiet")
        self.git("checkout", "--quiet", release.BRANCH)
        fix = self.commit("Fix it")
        self.git("push", "--quiet")
        self.pulls = [self.pull("OPEN", fix)]
        self.assertEqual({}, self.prepare())
        self.assertEqual(fix, self.remote(f"refs/heads/{release.BRANCH}"))

        os.chdir(self.folder / "person")
        self.git("checkout", "--quiet", "-B", "main", "origin/main")
        self.git("merge", "--quiet", "--squash", release.BRANCH)
        merged = self.commit("Require laravel-rust 0.8")
        self.git("push", "--quiet", "origin", "main")
        self.pulls = [self.pull("MERGED", fix)]
        outputs = self.prepare()
        self.assertEqual({"action": "resume", "sha": merged, "tag": "v0.4.0"}, outputs)
        self.land(outputs)
        self.assertEqual(merged, self.remote("refs/tags/v0.4.0"))

        # The squashed branch is still there, but doesn't hold up the next update.
        self.crate = PUBLISHED + crate(v0_4_0="0.8")
        self.framework = framework("0.9.0")
        self.assertEqual("v0.5.0", self.prepare()["tag"])

    def test_tagged_but_not_published_resumes_the_tagged_commit(self):
        outputs = self.prepare()
        self.land(outputs)
        os.chdir(self.folder / "person")
        self.git("pull", "--quiet", "origin", "main")
        self.commit("Later work")
        self.git("push", "--quiet", "origin", "HEAD:main")
        again = self.prepare()
        self.assertEqual({"action": "resume", "sha": outputs["sha"], "tag": "v0.4.0"}, again)
        self.land(again)
        self.crate = PUBLISHED + crate(v0_4_0="0.8")
        self.assertEqual({}, self.prepare())

    def test_a_fix_pushed_during_the_checks_stops_the_release(self):
        main = self.remote("refs/heads/main")
        outputs = self.prepare()
        os.chdir(self.folder / "person")
        self.git("fetch", "--quiet")
        self.git("checkout", "--quiet", release.BRANCH)
        self.commit("Fix it")
        self.git("push", "--quiet")
        with self.assertRaises(SystemExit):
            self.land(outputs)
        self.assertEqual(main, self.remote("refs/heads/main"))
        self.assertEqual("", self.remote("refs/tags/v0.4.0"))

    def test_main_moving_during_the_checks_leaves_it_and_the_tag_alone(self):
        outputs = self.prepare()
        os.chdir(self.folder / "person")
        moved = self.commit("Meanwhile")
        self.git("push", "--quiet", "origin", "HEAD:main")
        with self.assertRaises(SystemExit):
            self.land(outputs)
        self.assertEqual(moved, self.remote("refs/heads/main"))
        self.assertEqual("", self.remote("refs/tags/v0.4.0"))
        self.land(self.prepare())
        self.assertNotEqual("", self.remote("refs/tags/v0.4.0"))


if __name__ == "__main__":
    unittest.main()
