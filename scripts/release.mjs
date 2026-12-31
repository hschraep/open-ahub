#!/usr/bin/env node
// open-ahub release pipeline.
//
//   1. tauri build (signed — bundle.createUpdaterArtifacts in tauri.conf.json)
//   2. latest.json (Tauri updater manifest) from the generated .sig files
//   3. git tag v<version> + push (master + tag)
//   4. GitHub release with all artifacts (gh CLI → GITHUB_TOKEN → manual hint)
//
// The bundles are host-OS specific: Windows produces msi/nsis/portable-exe,
// Linux produces rpm/deb/appimage. Run this once per OS for the same version
// and it links into the *same* GitHub release — the published latest.json is
// fetched and merged, so a single release ends up serving both platforms
// (the updater reads one manifest with a `platforms` entry per OS — on Linux
// one per bundle type: `linux-x86_64` for AppImage plus `-deb`/`-rpm`, see
// the artifacts section).
//
// Usage:
//   node scripts/release.mjs [--no-build] [--no-tag] [--no-publish] [--notes "..."]
//
// Signing key (private — NEVER commit it):
//   TAURI_KEY_FILE                       path to the private key
//                                        (default: ~/.tauri/open-ahub.key)
//   TAURI_SIGNING_PRIVATE_KEY_PASSWORD   only if the key has a password
//
// GitHub auth for the release (pick one):
//   gh CLI logged in, or GITHUB_TOKEN env var.

import { execFileSync, spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const args = process.argv.slice(2);
const has = (f) => args.includes(f);
const argVal = (name) => {
  const i = args.indexOf(name);
  return i !== -1 && args[i + 1] ? args[i + 1] : null;
};

const git = (...a) =>
  execFileSync("git", a, { cwd: root, encoding: "utf8" }).trim();

function fail(msg) {
  console.error(`\nrelease: ${msg}`);
  process.exit(1);
}

// ---------------------------------------------------------------- platform
const isWindows = process.platform === "win32";
const isLinux = process.platform === "linux";
if (!isWindows && !isLinux) {
  fail(`unsupported host OS for a release: ${process.platform} (run on Windows or Linux)`);
}
// Base key in latest.json `platforms` — the updater matches it against the
// running OS (`${arch}` is x86_64 on every supported target). On Linux the
// installer-specific keys (`-deb`, `-rpm`) are added on top of it below.
const platformKey = isWindows ? "windows-x86_64" : "linux-x86_64";

// ---------------------------------------------------------------- version
// tauri.conf.json drives the artifact names — package.json and Cargo.toml
// must stay in sync with it (a mismatch produces ENOENT on the .sig files).
const version = JSON.parse(
  fs.readFileSync(path.join(root, "src-tauri", "tauri.conf.json"), "utf8")
).version;
const pkg = JSON.parse(fs.readFileSync(path.join(root, "package.json"), "utf8"));
if (pkg.version !== version) {
  fail(`version mismatch: package.json ${pkg.version} != tauri.conf.json ${version}`);
}
const cargoToml = fs.readFileSync(path.join(root, "src-tauri", "Cargo.toml"), "utf8");
const cargoVersion = cargoToml.match(/^version\s*=\s*"([^"]+)"/m);
if (cargoVersion && cargoVersion[1] !== version) {
  fail(`version mismatch: Cargo.toml ${cargoVersion[1]} != tauri.conf.json ${version}`);
}
const tag = `v${version}`;
console.log(`open-ahub release ${version} (tag ${tag}, platform ${platformKey})`);

// ---------------------------------------------------------------- repo
const remote = git("remote", "get-url", "origin");
const m = remote.match(/github\.com[:/](.+?)(?:\.git)?$/);
if (!m) fail(`cannot parse GitHub repo from origin: ${remote}`);
const ownerRepo = m[1];
const releaseBase = `https://github.com/${ownerRepo}`;

// ---------------------------------------------------------------- build
if (!has("--no-build")) {
  const keyFile =
    process.env.TAURI_KEY_FILE ||
    path.join(os.homedir(), ".tauri", "open-ahub.key");
  if (!fs.existsSync(keyFile)) {
    fail(
      `signing key not found at ${keyFile}\n` +
        `generate one with: npx tauri signer generate --ci -w <path> ` +
        `(keep the private key safe — without it no updates can be signed)`
    );
  }
  const env = {
    ...process.env,
    TAURI_SIGNING_PRIVATE_KEY: fs.readFileSync(keyFile, "utf8"),
  };
  // On Linux the configured targets (msi/nsis) do not apply, so the bundle
  // set is passed explicitly — same list as `npm run build:linux`.
  const buildArgs = isWindows
    ? ["tauri", "build"]
    : ["tauri", "build", "--bundles", "rpm,deb,appimage"];
  const r = spawnSync("npx", buildArgs, {
    cwd: root,
    env,
    stdio: "inherit",
    shell: isWindows,
  });
  if (r.status !== 0) fail("tauri build failed");
}

// ---------------------------------------------------------------- artifacts
const bundleDir = path.join(root, "src-tauri", "target", "release", "bundle");

// Collects the files to upload plus the { key, asset } pairs that feed the
// latest.json `platforms` entries produced by this run.
const assets = [];
let updaterEntries = [];

if (isWindows) {
  const nsisExe = path.join(bundleDir, "nsis", `open-ahub_${version}_x64-setup.exe`);
  const msiFile = path.join(bundleDir, "msi", `open-ahub_${version}_x64_en-US.msi`);
  const portableExe = path.join(root, "src-tauri", "target", "release", "open-ahub.exe");
  for (const f of [nsisExe, msiFile, portableExe]) {
    if (!fs.existsSync(f)) fail(`missing build artifact: ${f}`);
  }
  assets.push(nsisExe, msiFile, portableExe);
  updaterEntries = [{ key: platformKey, asset: nsisExe }];
} else {
  // Linux bundle names carry the arch/version, so discover them instead of
  // hardcoding — but filter by the CURRENT version: the bundle dir can hold
  // artifacts from older test builds, and uploading those into this release
  // would ship mismatched bundles (happened with 0.6.0 rpm/deb in v0.7.0).
  const inBundle = (dir, test) => {
    const d = path.join(bundleDir, dir);
    if (!fs.existsSync(d)) return [];
    return fs
      .readdirSync(d)
      .filter((f) => test(f) && !f.endsWith(".sig"))
      .map((f) => path.join(d, f))
      .sort();
  };
  const rpms = inBundle("rpm", (f) => f.endsWith(".rpm") && f.includes(`open-ahub-${version}`));
  const debs = inBundle("deb", (f) => f.endsWith(".deb") && f.includes(`open-ahub_${version}`));
  const images = inBundle("appimage", (f) => /\.AppImage(\.tar\.gz)?$/.test(f) && f.includes(`open-ahub_${version}`));
  if (!images.length) fail("missing build artifact: AppImage (the Linux updater target)");
  // Prefer the .tar.gz the updater downloads; fall back to a signed bare one.
  const signedImages = images.filter((f) => fs.existsSync(`${f}.sig`));
  if (!signedImages.length) fail("no AppImage with a .sig found — is createUpdaterArtifacts enabled?");
  const appImage =
    signedImages.find((f) => f.endsWith(".AppImage.tar.gz")) || signedImages[0];
  assets.push(...rpms, ...debs, ...images);

  // The updater plugin validates the downloaded payload against the bundle
  // type the running app was installed from (the bundler patches it into the
  // binary) and looks up `{os}-{arch}-{installer}` BEFORE falling back to the
  // generic `{os}-{arch}` key. A deb/rpm install offered the AppImage
  // therefore dies with "invalid updater binary format" — so every bundle
  // type needs its own signed entry. The bundler writes a .sig for each of
  // them when createUpdaterArtifacts is enabled.
  const signedOf = (files, what) => {
    const f = files.find((x) => fs.existsSync(`${x}.sig`));
    if (!f) fail(`no ${what} with a .sig found — is createUpdaterArtifacts enabled?`);
    return f;
  };
  updaterEntries = [
    // Generic key = AppImage installs (they fall back to it); the suffixed
    // keys are what deb/rpm installs look up first.
    { key: platformKey, asset: appImage },
    { key: `${platformKey}-deb`, asset: signedOf(debs, ".deb") },
    { key: `${platformKey}-rpm`, asset: signedOf(rpms, ".rpm") },
  ];
}

// ---------------------------------------------------------------- latest.json
let notes = argVal("--notes");
if (notes && fs.existsSync(notes)) {
  // --notes takes inline text OR a path to a notes file (the release
  // wrapper passes a file) — read the file contents in the latter case,
  // otherwise the path itself would end up in the release body/latest.json.
  notes = fs.readFileSync(notes, "utf8");
}
if (!notes) {
  try {
    const prev = git("describe", "--tags", "--abbrev=0", "--match", "v*");
    notes = git("log", `${prev}..HEAD`, "--no-merges", "--pretty=format:- %s");
  } catch {
    notes = git("log", "-10", "--no-merges", "--pretty=format:- %s");
  }
}

// Entries this run produces. Entries from this run replace same-key entries
// already published (a re-release must not keep stale signatures).
const freshPlatforms = Object.fromEntries(
  updaterEntries.map(({ key, asset }) => [
    key,
    {
      signature: fs.readFileSync(`${asset}.sig`, "utf8").trim(),
      url: `${releaseBase}/releases/download/${tag}/${path.basename(asset)}`,
    },
  ])
);

// If this version was already released for the other OS, merge the published
// manifest so one release serves both platforms. The asset URL is public, so
// this works without any GitHub auth.
let platforms = freshPlatforms;
let mergedFrom = null;
try {
  const res = await fetch(`${releaseBase}/releases/download/${tag}/latest.json`);
  if (res.ok) {
    const existing = await res.json();
    if (existing && existing.platforms) {
      platforms = { ...existing.platforms, ...freshPlatforms };
      mergedFrom = Object.keys(existing.platforms).join(", ");
    }
  }
} catch {
  /* no release for this tag yet — first platform */
}
const manifest = {
  version,
  notes,
  pub_date: new Date().toISOString(),
  platforms,
};
const manifestPath = path.join(bundleDir, "latest.json");
fs.writeFileSync(manifestPath, JSON.stringify(manifest, null, 2) + "\n");
console.log(
  `wrote ${manifestPath} (platforms: ${Object.keys(platforms).join(", ")}${
    mergedFrom ? `, merged from existing: ${mergedFrom}` : ""
  })`
);

assets.push(manifestPath);

// ---------------------------------------------------------------- tag + push
const tagExists = !!git("tag", "--list", tag);
if (!has("--no-tag")) {
  if (git("status", "--porcelain", "--untracked-files=no")) {
    fail("working tree not clean — commit everything before releasing");
  }
  if (tagExists) {
    console.log(`tag ${tag} already exists — adding to the existing release`);
  } else {
    git("tag", tag);
    git("push", "origin", "master");
    git("push", "origin", tag);
    console.log(`tagged ${tag} and pushed master + tag`);
  }
}

// ---------------------------------------------------------------- publish
const hasGh = spawnSync("gh", ["--version"], { stdio: "ignore", shell: isWindows }).status === 0;

if (has("--no-publish")) {
  console.log(`\nnot published (--no-publish). Artifacts ready:`);
  assets.forEach((f) => console.log(`  ${f}`));
} else if (hasGh) {
  // gh sees whether the release already exists; if so we upload (and
  // --clobber replaces latest.json) instead of creating a second release.
  const releaseExists =
    spawnSync("gh", ["release", "view", tag, "--json", "id"], {
      cwd: root,
      stdio: "ignore",
      shell: isWindows,
    }).status === 0;
  const ghArgs = releaseExists
    ? ["release", "upload", tag, ...assets, "--clobber"]
    : ["release", "create", tag, ...assets, "--title", `open-ahub ${version}`, "--notes", notes];
  const r = spawnSync("gh", ghArgs, {
    cwd: root,
    stdio: "inherit",
    shell: isWindows,
  });
  if (r.status !== 0) fail(`gh ${releaseExists ? "release upload" : "release create"} failed`);
} else if (process.env.GITHUB_TOKEN) {
  await publishViaApi();
} else {
  console.log(
    `\nno gh CLI and no GITHUB_TOKEN — publish manually:\n` +
      `  1. ${releaseBase}/releases/new?tag=${tag}\n` +
      `  2. upload these files (latest.json MUST be an asset — the updater reads it):\n` +
      assets.map((f) => `     ${f}`).join("\n")
  );
  process.exit(0);
}

async function publishViaApi() {
  const headers = {
    Authorization: `Bearer ${process.env.GITHUB_TOKEN}`,
    Accept: "application/vnd.github+json",
    "User-Agent": "open-ahub-release",
  };
  const apiBase = `https://api.github.com/repos/${ownerRepo}`;

  // Reuse an existing release for this tag (second platform of a version),
  // otherwise create it.
  let release = null;
  const getRes = await fetch(`${apiBase}/releases/tags/${tag}`, { headers });
  if (getRes.ok) release = await getRes.json();
  if (!release) {
    const res = await fetch(`${apiBase}/releases`, {
      method: "POST",
      headers,
      body: JSON.stringify({
        tag_name: tag,
        name: `open-ahub ${version}`,
        body: notes,
        draft: false,
        prerelease: false,
      }),
    });
    release = await res.json();
    if (!res.ok) fail(`release create failed: ${res.status} ${JSON.stringify(release)}`);
  }

  const existingAssets = new Map((release.assets || []).map((a) => [a.name, a.id]));
  for (const file of assets) {
    const name = path.basename(file);
    if (existingAssets.has(name)) {
      // Replace (latest.json of the other platform run lives here).
      const del = await fetch(`${apiBase}/releases/assets/${existingAssets.get(name)}`, {
        method: "DELETE",
        headers,
      });
      if (!del.ok && del.status !== 404) {
        fail(`asset delete failed (${name}): ${del.status}`);
      }
    }
    const up = await fetch(
      `https://uploads.github.com/repos/${ownerRepo}/releases/${release.id}/assets?name=${encodeURIComponent(name)}`,
      {
        method: "POST",
        headers: { ...headers, "Content-Type": "application/octet-stream" },
        body: fs.readFileSync(file),
      }
    );
    if (!up.ok) fail(`asset upload failed (${name}): ${up.status}`);
    console.log(`uploaded ${name}`);
  }
  console.log(`\npublished: ${release.html_url}`);
}