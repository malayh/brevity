set shell := ["bash", "-euo", "pipefail", "-c"]

release target version:
    #!/usr/bin/env bash
    set -euo pipefail
    target="{{target}}"
    ver="{{version}}"
    ver="${ver#v}"
    if [[ "$target" != "core" && "$target" != "ui" ]]; then
      echo "usage: just release <core|ui> <version>" >&2
      exit 1
    fi
    if [[ ! "$ver" =~ ^[0-9]+\.[0-9]+\.[0-9]+([+-][0-9A-Za-z.-]+)?$ ]]; then
      echo "invalid version: $ver (expected semver like 0.1.0)" >&2
      exit 1
    fi
    if [[ -n "$(git status --porcelain)" ]]; then
      echo "working tree is not clean; commit or stash changes first" >&2
      exit 1
    fi
    tag="${target}-v${ver}"
    if git rev-parse -q --verify "refs/tags/${tag}" >/dev/null; then
      echo "tag ${tag} already exists locally" >&2
      exit 1
    fi
    if git ls-remote --tags origin "refs/tags/${tag}" | grep -q "${tag}"; then
      echo "tag ${tag} already exists on origin" >&2
      exit 1
    fi
    if [[ "$target" == "core" ]]; then
      node -e '
        const fs = require("node:fs");
        const ver = process.argv[1];
        const cargo = fs.readFileSync("Cargo.toml", "utf8");
        const re = /(\[workspace\.package\][^\[]*?version\s*=\s*")([^"]+)(")/s;
        if (!re.test(cargo)) { process.exit(1); }
        fs.writeFileSync("Cargo.toml", cargo.replace(re, `$1${ver}$3`));
        if (fs.existsSync("Cargo.lock")) {
          let lock = fs.readFileSync("Cargo.lock", "utf8");
          for (const pkg of ["brevity-core", "brevity-proto", "brevityd", "brevity-cli"]) {
            const pRe = new RegExp(`(\\[\\[package\\]\\]\\nname = "${pkg}"\\nversion = ")([^"]+)(")`, "g");
            lock = lock.replace(pRe, `$1${ver}$3`);
          }
          fs.writeFileSync("Cargo.lock", lock);
        }
      ' "$ver"
      git add Cargo.toml Cargo.lock
    else
      npm --prefix web version "$ver" --no-git-tag-version --allow-same-version >/dev/null
      git add web/package.json web/package-lock.json
    fi
    if ! git diff --cached --quiet; then
      git commit -m "release(${target}): v${ver}"
    fi
    git tag -a "$tag" -m "Release ${target} v${ver}"
    git push origin HEAD
    git push origin "$tag"
    echo "Pushed ${tag}. Watch workflow: gh run watch"
