#!/usr/bin/env node
// Builds the Rust engine to WebAssembly and generates the JS bindings in src/wasm/pkg.
// One module per feature set, so the app only downloads what a job needs:
//   engine_image  images (all formats except AVIF output)
//   engine_audio  audio
//   engine_avif   image decoders plus the AVIF encoder (~2.7 MB more)
// Requires: rustup target wasm32-unknown-unknown, and wasm-bindgen-cli matching the
// wasm-bindgen version pinned in Cargo.lock.
import { execFileSync } from "node:child_process";
import { readFileSync, rmSync, statSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const appDir = join(dirname(fileURLToPath(import.meta.url)), "..");
const repoRoot = join(appDir, "..", "..");
const outDir = join(appDir, "src", "wasm", "pkg");
const wasm = join(repoRoot, "target", "wasm32-unknown-unknown", "release", "wasm_bindings.wasm");

const run = (cmd, args) => execFileSync(cmd, args, { cwd: repoRoot, stdio: "inherit" });

function checkBindgenVersion() {
  const lock = readFileSync(join(repoRoot, "Cargo.lock"), "utf8");
  const locked = lock.match(/name = "wasm-bindgen"\nversion = "([^"]+)"/)?.[1];
  let installed;
  try {
    installed = execFileSync("wasm-bindgen", ["--version"]).toString().trim().split(" ")[1];
  } catch {
    fail(`wasm-bindgen not found. Install it with:\n  cargo install wasm-bindgen-cli --version ${locked} --locked`);
  }
  if (locked && installed !== locked) {
    fail(
      `wasm-bindgen ${installed} is installed but Cargo.lock pins ${locked}. Run:\n  cargo install wasm-bindgen-cli --version ${locked} --locked`,
    );
  }
}

function fail(message) {
  console.error(`\nbuild:wasm: ${message}\n`);
  process.exit(1);
}

const MODULES = ["image", "audio", "avif"];

checkBindgenVersion();
rmSync(outDir, { recursive: true, force: true });
for (const feature of MODULES) {
  run("cargo", [
    "build",
    "--release",
    "--target",
    "wasm32-unknown-unknown",
    "-p",
    "wasm-bindings",
    "--no-default-features",
    "--features",
    feature,
  ]);
  const name = `engine_${feature}`;
  run("wasm-bindgen", [
    wasm,
    "--out-dir",
    outDir,
    "--out-name",
    name,
    "--target",
    "web",
    "--typescript",
    "--omit-default-module-path",
  ]);
  const size = statSync(join(outDir, `${name}_bg.wasm`)).size;
  console.log(`build:wasm: ${name} ${(size / 1024 / 1024).toFixed(2)} MiB`);
}
