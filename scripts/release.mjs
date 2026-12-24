#!/usr/bin/env node
// open-ahub release pipeline.
//
//   1. tauri build (signed — bundle.createUpdaterArtifacts in tauri.conf.json)
//   2. latest.json (Tauri updater manifest) from the generated .sig files
//   3. git tag v<version> + push (master + tag)
//   4. GitHub release with all artifacts (gh CLI → GITHUB_TOKEN → manual hint)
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
console.log(`open-ahub release ${version} (tag ${tag})`);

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
  const r = spawnSync("npx", ["tauri", "build"], {
    cwd: root,
    env,
    stdio: "inherit",
    shell: process.platform === "win32",
  });
  if (r.status !== 0) fail("tauri build failed");
}

// ---------------------------------------------------------------- artifacts
const bundleDir = path.join(root, "src-tauri", "target", "release", "bundle");
const nsisExe = path.join(bundleDir, "nsis", `open-ahub_${version}_x64-setup.exe`);
const msiFile = path.join(bundleDir, "msi", `open-ahub_${version}_x64_en-US.msi`);
const portableExe = path.join(root, "src-tauri", "target", "release", "open-ahub.exe");
for (const f of [nsisExe, msiFile, portableExe]) {
  if (!fs.existsSync(f)) fail(`missing build artifact: ${f}`);
}
const nsisSig = fs.readFileSync(`${nsisExe}.sig`, "utf8").trim();

// ---------------------------------------------------------------- latest.json
let notes = argVal("--notes");
if (!notes) {
  try {
    const prev = git("describe", "--tags", "--abbrev=0", "--match", "v*");
    notes = git("log", `${prev}..HEAD`, "--no-merges", "--pretty=format:- %s");
  } catch {
    notes = git("log", "-10", "--no-merges", "--pretty=format:- %s");
  }
}
const manifest = {
  version,
  notes,
  pub_date: new Date().toISOString(),
  platforms: {
    "windows-x86_64": {
      signature: nsisSig,
      url: `${releaseBase}/releases/download/${tag}/${path.basename(nsisExe)}`,
    },
  },
};
const manifestPath = path.join(bundleDir, "latest.json");
fs.writeFileSync(manifestPath, JSON.stringify(manifest, null, 2) + "\n");
console.log(`wrote ${manifestPath}`);

const assets = [nsisExe, msiFile, portableExe, manifestPath];

// ---------------------------------------------------------------- tag + push
if (!has("--no-tag")) {
  if (git("status", "--porcelain", "--untracked-files=no")) {
    fail("working tree not clean — commit everything before releasing");
  }
  const existing = git("tag", "--list", tag);
  if (existing) fail(`tag ${tag} already exists`);
  git("tag", tag);
  git("push", "origin", "master");
  git("push", "origin", tag);
  console.log(`tagged ${tag} and pushed master + tag`);
}

// ---------------------------------------------------------------- publish
const filesArg = assets.map((f) => JSON.stringify(f)).join(" ");
if (has("--no-publish")) {
  console.log(`\nnot published (--no-publish). Artifacts ready:`);
  assets.forEach((f) => console.log(`  ${f}`));
} else if (spawnSync("gh", ["--version"], { stdio: "ignore" }).status === 0) {
  const r = spawnSync(
    "gh",
    ["release", "create", tag, ...assets, "--title", `open-ahub ${version}`, "--notes", notes],
    { cwd: root, stdio: "inherit", shell: process.platform === "win32" }
  );
  if (r.status !== 0) fail("gh release create failed");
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
  const res = await fetch(`https://api.github.com/repos/${ownerRepo}/releases`, {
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
  const release = await res.json();
  if (!res.ok) fail(`release create failed: ${res.status} ${JSON.stringify(release)}`);
  for (const file of assets) {
    const up = await fetch(
      `https://uploads.github.com/repos/${ownerRepo}/releases/${release.id}/assets?name=${encodeURIComponent(path.basename(file))}`,
      {
        method: "POST",
        headers: { ...headers, "Content-Type": "application/octet-stream" },
        body: fs.readFileSync(file),
      }
    );
    if (!up.ok) fail(`asset upload failed (${path.basename(file)}): ${up.status}`);
    console.log(`uploaded ${path.basename(file)}`);
  }
  console.log(`\npublished: ${release.html_url}`);
}