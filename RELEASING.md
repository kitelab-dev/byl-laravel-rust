# Releasing

## When a new laravel-rust comes out

`laravel-byl` requires one `0.x` series of `laravel-rust`, so each new series needs a release of this crate. The
[Release workflow](.github/workflows/release.yml) makes it every day, without asking:

1. It compares the newest stable `laravel-rust` on crates.io with the requirement in `Cargo.toml`. Pre-releases and
   yanked versions don't count, and a version the requirement covers needs nothing.
2. On the `auto/laravel-rust` branch it updates the requirement, this crate's version (0.3 to 0.4), `Cargo.lock`, the
   changelog and the README.
3. It runs all of CI on that commit.
4. When everything passes, main moves to that same commit, which is tagged and published. main doesn't get a merge commit.
5. When something fails, nothing is published, main stays as it was, and a pull request shows the failure. Later runs
   update that pull request.

A run looks at what is on main, tagged and on crates.io, not at what earlier runs did. Running it twice is safe, and a run
that stopped halfway is finished by the next one.

Anything already merged to main is released along with the update.

## Fixing a failed update

Push the fix to `auto/laravel-rust` and merge the pull request once CI passes. From your first commit on, the workflow
leaves the branch alone. The next run publishes what you merged; to do it at once:

```sh
gh workflow run release.yml
```

Close the pull request to not be asked about that version again. The checks still run every day, and the version is
released if they start to pass.

## Trying it

```sh
python3 .github/scripts/release.py plan           # what a run would do now
gh workflow run release.yml -f dry_run=true       # also prepares and checks the update, on a -dry-run branch
python3 -m unittest discover .github/scripts
```

## Releasing by hand

For your own changes, set the version, add it to the changelog, merge, and push the tag:

```sh
git tag v0.3.1 && git push origin v0.3.1
```

The workflow doesn't publish a version you set yourself until you tag it, unless main also has a newer `laravel-rust`
requirement than the crate on crates.io.

## What it depends on

- crates.io trusts `release.yml` and the `crates-io` environment of this repository. There is no token to store, and
  renaming either stops publishing.
- "Allow GitHub Actions to create and approve pull requests", in the repository's Actions settings, has to be on for the
  pull request after a failure.
- main has no rule against direct pushes. With one, the workflow can't move it.
- GitHub turns off a public repository's scheduled workflows after 60 days without activity, and mails about it. That
  also stops releases by tag. Turn it back on with `gh workflow enable release.yml`; the next run catches up.
