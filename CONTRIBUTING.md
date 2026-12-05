# CONTRIBUTING

Thank you for contributing to the project, any help is greatly appreciated.

## Issues

If you found a bug, have a question or feature suggestion, [open a new issue](https://github.com/necrom4/morsekit/issues/new).

> [!TIP]
> **Ensure the bug was not already reported** by searching existing [issues](https://github.com/necrom4/morsekit/issues).

## PRs

If you want to contribute with a PR, you must first set up your development environment.

1. Fork this repository and clone your fork:

   ```sh
   git clone https://github.com/<your-username>/morsekit.git
   cd morsekit
   ```

2. Install and activate [mise](https://mise.jdx.dev/getting-started.html).
3. Install the development tools:

   ```sh
   mise trust    # let mise read the configuration of this repository
   mise install  # install tools and run the hook installer
   ```

4. Verify that Git hooks are installed and check the project:

   ```sh
   hk install --mise  # install hooks if the post-install hook did not run
   mise run check     # run formatting checks, Clippy, and tests
   cargo run --release
   ```

Create a branch for your change, make small conventional commits, and push it
to your fork. Open a pull request against `master` and link the relevant issue
in its description, for example `Closes #123`. The Git hooks run checks locally;
CI runs checks again on the pull request.

> [!TIP]
> If you want to help but don't know how, there may be issues labeled [good first issue](https://github.com/Necrom4/morsekit/issues?q=is%3Aissue+state%3Aopen+label%3A%22good+first+issue%22) waiting for you!
