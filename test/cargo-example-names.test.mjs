import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';
import { duplicateExampleNames, exampleNames } from '../scripts/cargo-example-names.mjs';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');

test('workspace example names are unique across crates (MP-R1-WP01 P2)', () => {
  assert.deepEqual(duplicateExampleNames(root), []);
  assert.ok(exampleNames(path.join(root, 'crates/archive-core')).includes('import_trio_local'));
  assert.ok(exampleNames(path.join(root, 'crates/index-core')).includes('import_trio_local_vault'));
  assert.ok(!exampleNames(path.join(root, 'crates/index-core')).includes('import_trio_local'));
});

test('a name shared by two crates is reported, explicit or auto-discovered', () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'mp-example-names-'));
  try {
    fs.writeFileSync(path.join(dir, 'Cargo.toml'), '[workspace]\nmembers = ["a", "b", "c"]\n');
    for (const member of ['a', 'b', 'c']) fs.mkdirSync(path.join(dir, member, 'examples'), { recursive: true });
    fs.writeFileSync(path.join(dir, 'a/Cargo.toml'), '[package]\nname = "a"\n');
    fs.writeFileSync(path.join(dir, 'a/examples/harness.rs'), 'fn main() {}\n');
    fs.writeFileSync(
      path.join(dir, 'b/Cargo.toml'),
      '[package]\nname = "b"\n\n[[example]]\nname = "harness"\nrequired-features = ["x"]\n',
    );
    fs.writeFileSync(path.join(dir, 'b/examples/harness.rs'), 'fn main() {}\n');
    fs.writeFileSync(
      path.join(dir, 'c/Cargo.toml'),
      '[package]\nname = "c"\n\n[[example]]\nname = "other"\npath = "examples/harness.rs"\n',
    );
    fs.writeFileSync(path.join(dir, 'c/examples/harness.rs'), 'fn main() {}\n');
    assert.deepEqual(duplicateExampleNames(dir), [{ name: 'harness', crates: ['a', 'b'] }]);
    assert.deepEqual(exampleNames(path.join(dir, 'c')), ['other']);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});
