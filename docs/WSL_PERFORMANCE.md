# WSL performance: keep projects on the Linux filesystem

WSL2 runs a real Linux virtual disk. Your Windows drive (`C:\...`) appears
inside WSL at `/mnt/c/...`, but every file access there crosses a translation
layer back to Windows (NTFS via 9P). Builds do thousands of tiny file
operations (Cargo, Gradle, npm), so the same build can be **5–10× slower**
from `/mnt/c/...` than from the Linux filesystem.

## The tip

Inside WSL, keep the project **and its build caches** on the Linux side:

```bash
cd ~                  # Linux home, NOT /mnt/c/Users/you/...
git clone <repo> my-project
cd my-project
# cargo target/, node_modules/, .gradle/ all stay on the Linux disk
```

Rule of thumb: if `pwd` starts with `/mnt/`, you're on the slow path for
builds. Move the repo (and let caches rebuild once on the Linux side) when
a build feels inexplicably slow — Gradle and Metro/`run-android` hangs are
especially sensitive to this.

## HARU-specific notes

- HARU Desktop running natively on Windows is unaffected — this only bites
  builds/tools running **inside WSL** (WSL terminal, `wsl` tool target, or
  a Linux remote host, where the same advice is simply "native disk").
- The inverse also matters: tools on Windows reading a project that lives
  under `\\wsl.localhost\...` cross the same layer in reverse. Keep the
  checkout on the side that builds it.
- Nothing to configure in HARU: it operates on whatever path you open.
  The fix is choosing where the checkout lives before the first build.
