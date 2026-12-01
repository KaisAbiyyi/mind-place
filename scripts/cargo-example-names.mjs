// Cargo builds the examples of every workspace crate into the same
// target/<profile>/examples/ folder, so two crates with an example of the same
// name overwrite each other's binary and `cargo run --example` can run the
// wrong one without relinking (MP-R1-WP01 qualification finding P2). This
// lists every example name per workspace member: explicit `[[example]]`
// entries plus auto-discovered `examples/<name>.rs` and `examples/<name>/main.rs`.
import fs from 'node:fs';
import path from 'node:path';

function workspaceMembers(root) {
  const cargo = fs.readFileSync(path.join(root, 'Cargo.toml'), 'utf8');
  const list = cargo.match(/^members\s*=\s*\[([^\]]*)\]/m)?.[1];
  if (!list) throw new Error('Cannot read workspace members from Cargo.toml');
  return [...list.matchAll(/"([^"]+)"/g)].map((match) => match[1]);
}

export function exampleNames(crateDir) {
  const names = new Set();
  const explicitPaths = new Set();
  const manifest = fs.readFileSync(path.join(crateDir, 'Cargo.toml'), 'utf8');
  for (const block of manifest.split(/^\[\[example\]\]\s*$/m).slice(1)) {
    const body = block.split(/^\[/m)[0];
    const name = body.match(/^\s*name\s*=\s*"([^"]+)"/m)?.[1];
    if (!name) throw new Error(`[[example]] without a name in ${crateDir}`);
    names.add(name);
    const explicitPath = body.match(/^\s*path\s*=\s*"([^"]+)"/m)?.[1];
    explicitPaths.add(path.normalize(explicitPath ?? `examples/${name}.rs`));
  }
  if (!/^\s*autoexamples\s*=\s*false/m.test(manifest)) {
    const dir = path.join(crateDir, 'examples');
    if (fs.existsSync(dir)) {
      for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
        if (entry.isFile() && entry.name.endsWith('.rs')) {
          const relative = path.normalize(`examples/${entry.name}`);
          if (!explicitPaths.has(relative)) names.add(entry.name.slice(0, -3));
        } else if (entry.isDirectory() && fs.existsSync(path.join(dir, entry.name, 'main.rs'))) {
          const relative = path.normalize(`examples/${entry.name}/main.rs`);
          if (!explicitPaths.has(relative)) names.add(entry.name);
        }
      }
    }
  }
  return [...names];
}

/** `[{ name, crates: [...] }]` for every example name defined by more than one workspace crate. */
export function duplicateExampleNames(root) {
  const owners = new Map();
  for (const member of workspaceMembers(root)) {
    for (const name of exampleNames(path.join(root, member))) {
      owners.set(name, [...(owners.get(name) ?? []), member]);
    }
  }
  return [...owners]
    .filter(([, crates]) => crates.length > 1)
    .map(([name, crates]) => ({ name, crates }));
}
