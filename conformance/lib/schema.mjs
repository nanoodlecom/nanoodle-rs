// Validate real reports and the examples in the manual with the same rules.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

const schema = JSON.parse(readFileSync(new URL("../../docs/report.schema.json", import.meta.url), "utf8"));

/* ---------- a JSON Schema checker for the keywords that report.schema.json uses ---------- */

const KNOWN = new Set(["$schema", "$id", "$ref", "$defs", "title", "description", "type", "const", "enum", "anyOf", "required",
  "properties", "additionalProperties", "items", "pattern", "minimum", "minLength"]);
const typeOf = (v) => (v === null ? "null" : Array.isArray(v) ? "array" : typeof v);

export function violations(value, rule, at = "report") {
  if (typeof rule === "boolean") return rule ? [] : [`${at}: not allowed`];
  for (const key of Object.keys(rule)) assert.ok(KNOWN.has(key), `the checker does not know "${key}"`);
  const out = [], bad = (what) => out.push(`${at}: ${what}, got ${JSON.stringify(value)?.slice(0, 80)}`);
  if (rule.$ref) {
    const name = /^#\/\$defs\/([^/]+)$/.exec(rule.$ref)?.[1];
    assert.ok(name && Object.hasOwn(schema.$defs, name), "unknown report schema reference " + rule.$ref);
    out.push(...violations(value, schema.$defs[name], at));
  }
  const type = typeOf(value);
  if (rule.type && ![rule.type].flat().includes(type)) return [`${at}: expected ${rule.type}, got ${type}`];
  if ("const" in rule && value !== rule.const) bad(`expected ${rule.const}`);
  if (rule.enum && !rule.enum.includes(value)) bad(`expected one of ${rule.enum}`);
  if (rule.anyOf && !rule.anyOf.some((one) => !violations(value, one, at).length)) {
    // Report the option whose type fits, not "expected null".
    const wrongType = (found) => found[0].startsWith(`${at}: expected`) && /, got [a-z]+$/.test(found[0]);
    out.push(...rule.anyOf.map((one) => violations(value, one, at)).sort((a, b) => wrongType(a) - wrongType(b) || a.length - b.length)[0]);
  }
  if (type === "string" && rule.pattern && !new RegExp(rule.pattern).test(value)) bad(`expected ${rule.pattern}`);
  if (type === "string" && rule.minLength && [...value].length < rule.minLength) bad("expected text");
  if (type === "number" && value < (rule.minimum ?? -Infinity)) bad(`expected at least ${rule.minimum}`);
  if (type === "array" && "items" in rule) value.forEach((item, i) => out.push(...violations(item, rule.items, `${at}[${i}]`)));
  if (type === "object") {
    for (const key of rule.required ?? []) if (!Object.hasOwn(value, key)) out.push(`${at}: no "${key}"`);
    for (const [key, item] of Object.entries(value)) {
      const next = rule.properties && Object.hasOwn(rule.properties, key) ? rule.properties[key] : rule.additionalProperties;
      if (next !== undefined) out.push(...violations(item, next, `${at}.${key}`));
    }
  }
  return out;
}
