// Runs every example in `schemas/examples` through the schemas in JavaScript.
// `crates/core/tests/contracts.rs` runs the same files through the Rust side.
import { readdirSync, readFileSync } from 'node:fs';
import { Ajv2020 } from 'ajv/dist/2020.js';
import { describe, expect, test } from 'vitest';

const read = (file) => readFileSync(new URL(`../${file}`, import.meta.url), 'utf8');
const json = (file) => JSON.parse(read(file));
const names = (folder) => readdirSync(new URL(`../schemas/examples/${folder}`, import.meta.url));

const ajv = new Ajv2020({ allErrors: true, allowUnionTypes: true });
const check = (contract, document) => {
  const file = `schemas/${contract}.v1.schema.json`;
  const validate = ajv.getSchema(file) ?? ajv.addSchema(json(file), file).getSchema(file);
  validate(document);
  return (validate.errors ?? []).map((error) => ({ at: error.instancePath, rule: error.keyword }));
};

/** A document example with one thing broken. */
function broken(contract, { set = {}, repeat = {}, remove }) {
  const document = json(`schemas/examples/valid/${contract}.docs.json`);
  const locate = (pointer) => {
    const keys = pointer.split('/').slice(1);
    const key = keys.pop();
    return [keys.reduce((value, name) => value[name], document), key];
  };
  const assign = (pointer, value) => {
    const [parent, key] = locate(pointer);
    parent[key] = value;
  };
  for (const [pointer, value] of Object.entries(set)) assign(pointer, value);
  for (const [pointer, [value, times]] of Object.entries(repeat)) {
    assign(
      pointer,
      typeof value === 'string' ? value.repeat(times) : Array(times).fill(value).flat(),
    );
  }
  if (remove) {
    const [parent, key] = locate(remove);
    delete parent[key];
  }
  return document;
}

test.each(names('valid'))('valid: %s', (file) => {
  expect(check(file.split('.')[0], json(`schemas/examples/valid/${file}`))).toEqual([]);
});

describe.each(names('invalid/schema'))('structure: %s', (file) => {
  const contract = file.replace('.json', '');
  test.each(json(`schemas/examples/invalid/schema/${file}`))('$name', ({ at, rule, ...change }) => {
    expect(check(contract, broken(contract, change))).toContainEqual({ at, rule });
  });
});

// Only Rust decides about these. The schema has to let them through.
describe.each(names('invalid/semantic'))('meaning: %s', (file) => {
  const contract = file.replace('.json', '');
  test.each(json(`schemas/examples/invalid/semantic/${file}`))('$name', (change) => {
    expect(check(contract, broken(contract, change))).toEqual([]);
  });
});

test('the documents show the same examples', () => {
  const shown = ['02_ARCHITECTURE_AND_CONTRACTS', '03_ENGINE_AI_AND_SECURITY_POLICY']
    .flatMap((name) => [...read(`docs/${name}.md`).matchAll(/```json\n(.*?)```/gs)])
    .map((match) => JSON.parse(match[1]))
    .filter((document) => document.schema)
    .map((document) => [document.schema.replace('ask2clip/', ''), document]);
  expect(shown.map(([contract]) => contract).sort()).toEqual(
    names('invalid/schema').map((file) => file.replace('.json', '')),
  );
  for (const [contract, document] of shown) {
    expect(json(`schemas/examples/valid/${contract}.docs.json`)).toEqual(document);
  }
});
