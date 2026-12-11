# Platforms

| Platform | Status | How |
|---|---|---|
| Linux x86_64 | supported | `install.sh`, npm, cargo |
| Windows | supported through WSL | install WSL (`wsl --install`), open the Ubuntu terminal, run the Linux installer there |
| Linux aarch64 | built, not yet tested on a clean machine | release asset `zorvik-aarch64-linux.tar.gz`; llama.cpp `ubuntu-arm64` / `vulkan-arm64` / `cuda-*-arm64` |
| macOS Apple Silicon | built, not yet tested on a clean machine | release asset `zorvik-aarch64-macos.tar.gz`; llama.cpp `macos-arm64` (Metal); model size picked from 65% of `hw.memsize` |
| macOS Intel, native Windows | not supported | `cargo install zorvik` may work; no prebuilt llama.cpp handling |

A platform moves to "supported" only after its clean-machine test in SHIP_PLAN §5 passes.

## WSL notes

- GPU: WSL2 exposes NVIDIA GPUs through `nvidia-smi`; zorvik picks the CUDA llama.cpp build.
- Keep your project inside the WSL filesystem (`~/code`), not `/mnt/c`, or file reads are slow.
- A llama.cpp or Ollama server running on Windows is reachable from WSL at the Windows host IP;
  set `url` in `~/.config/zorvik/config.toml`.
