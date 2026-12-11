# zorvik

A terminal coding agent for local and remote models. It reads your code, edits it with
search/replace, runs your tests, and lets you undo any turn with `/undo N`.

## Install

```sh
npm install -g zorvik-cli
```

The package is `zorvik-cli`; the command it installs is `zorvik`. Linux x86_64 only.
On install it downloads the matching release binary from GitHub and checks its sha256.

Then, in your project:

```sh
zorvik           # first run opens setup
zorvik doctor    # if anything is wrong
```

Full docs: https://github.com/kaorii-ako/Zorvik
