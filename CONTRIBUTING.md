# CONTRIBUTING

Thank you for contributing to the project, any help is greatly appreciated.

## Issues

If you found a bug, have a question or feature suggestion, [open a new issue](https://github.com/necrom4/morsekit/issues/new).

> [!TIP]
> **Ensure the bug was not already reported** by searching existing [issues](https://github.com/necrom4/morsekit/issues).

## PRs

If you want to contribute with a PR, you must first set up your development environment.

1. Fork this repository.
2. Install and activate [mise](https://mise.jdx.dev/getting-started.html).
3. `cd` into the morsekit repository and install the dependencies.

   ```sh
   mise trust    # let mise read the configuration of this repository
   mise install  # install the pinned tools and git hooks
   ```

4. Check that everything works.

   ```sh
   cargo run --release  # runs morsekit
   mise check           # runs hk checks
   ```

When you're ready, start writing granular and well written commits to a new branch.
When you push, `hk` will automatically run some checks for you; you can then create your PR.

> [!TIP]
> If you want to help but don't know how, there may be issues labeled [good first issue](https://github.com/Necrom4/morsekit/issues?q=is%3Aissue+state%3Aopen+label%3A%22good+first+issue%22) waiting for you!
