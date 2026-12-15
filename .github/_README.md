GitHub Actions CI for Iroha
===========================


> ### For the **smooth experience** please `pre-commit install` after `git clone`.

---------------------

### Workflows

There are GitHub Actions Workflows called [`Iroha1`](build-iroha1.src.yml) and [`Iroha1-fork`](build-iroha1-fork.src.yml). 


USAGE of Iroha1-fork
-----
[`Iroha1 PR qualification`](build-iroha1-fork.src.yml) tests pull requests
from forks and the same repository using `pull_request`, read-only permissions
and no registry login. It builds and tests Linux Debug and Release, stages
Debian packages, starts a local runtime image from those packages, checks live
and unreachable readiness endpoints, and exercises the macOS vcpkg entry point.
It does not publish.

For `iroha1-main` branch protection, wait for the new checks to pass on the
candidate, then replace `build-UD (ubuntu gcc-10 Debug normal)` and
`build-UR (ubuntu gcc-10 Release normal)` with `Linux GCC 14 (Debug)` and
`Linux GCC 14 (Release)`, from GitHub Actions. Keep DCO and review requirements.


USAGE of Iroha1
-----
GitHub Actions Workflow [`Iroha1`](build-iroha1.src.yml) solves task of automated build and deployment of Iroha1 in this fork (originally written for Hyperledger/iroha).
There are events when it is running:
- the Windows build also runs on **pull request**; publishing jobs do not
- on **push** to main or development branches including event when PR is **merged**
- on **workflow dispatch** to run WF manually on special branch with defined buildspec through web interface or via CLI tool
- _(under construction PR #XX) on **comment to PR** which contains buildspec._

Default `buildspec` for pushes is _`/build ubuntu debug release gcc-14`_

### Buildspec
Build matrix is a way to select among number of configurations to be built.
Build matrix is generated from buildspec string and handled by script [`chatops-gen-matrix.sh`](./chatops-gen-matrix.sh)

List of files
-----
- `build-iroha1.src.yml`
  Main file here. GitHub workflow YAML description with ANCHORS, code is not duplicated.
  IMPORTANT: regeneration required after edit, which is automated with pre-commit.
- `build-iroha1-fork.src.yml`
  Same as previous, but for forks
- `workflows/build-iroha1.yml`
  Result worflow taken by GitHub and generated with make-workflows script. Long file of repeated code. DO NOT EDIT MANUALLY.
- `workflows/build-iroha1-fork.yml`
  Same as previous, but for forks
- `make-workflows.sh`
  A tool to generate workflows/*.yml from *.src.yml - evaluates anchors. [Read the docs](_README.make-workflows.md).
- `chatops-gen-matrix.sh`
  Generates build matrixes form convenient user input. See `--help`
  ```
  USAGE:
    chatops-gen-matrix.sh --help
    chatops-gen-matrix.sh /build ubuntu clang
    chatops-gen-matrix.sh '/build ubuntu clang; /build macos release ursa'
    echo /build [build_spec...] | chatops-gen-matrix.sh
  EXAMPLE build_spec:
    /build ubuntu release gcc13
    /build macos llvm release; /build macos clang ursa release
    /build all
    /build ubuntu all              ## build all possible configurations on Ubuntu
    /build ubuntu burrow all       ## build release and debug on Ubuntu with Burrow
  AVAILABLE build_spec keywords:
    ubuntu|linux
    macos
    windows
    normal
    burrow
    ursa
    release|Release
    debug|Debug
    gcc|gcc-14|gcc14
    gcc-13|gcc13
    clang
    llvm
    msvc
    skip-testing|skip_testing
    all|everything|beforemerge|before_merge|before-merge|readytomerge|ready-to-merge|ready_to_merge
   ```
- `pre-commit-hook.sh`
  See docs of make-workflows. Use instead of pre-commit as `ln -s ../../.github/pre-commit-hook.sh .git/hooks/pre-commit`, reserv alternative.
- `TESTS_ALLOWED_TO_FAIL`
  Diagnostic builds may tolerate listed failures. Tag builds and every build selected for a published runtime image require all CTest categories to pass, including on branch pushes.

Worth noting
-----
None of workflows run for PRs that update only .md and .rst files. As sourse code of Iroha and dependencies do not change, building and testing is redundant.

Forks are not allowed to change `.github` folder, Dockerfiles and scripts in `docker` folder