import { readdirSync, readFileSync } from "node:fs";
import { join, resolve, sep } from "node:path";
import { expect, it } from "vitest";

it("keeps Tauri commands out of shared actions, hotkey dispatch and infrastructure", () => {
  const rustRoot = resolve(import.meta.dirname, "../../src-tauri/src");
  const files = readdirSync(rustRoot, { recursive: true, encoding: "utf8" })
    .map((path) => path.split(sep).join("/"))
    .filter((path) =>
      /^(actions|hotkey_action_controller|infrastructure)(?:\/.*)?\.rs$/.test(path)
    );

  // Recognize qualified calls, module imports (including aliases), and grouped imports.
  const commandsPath = /\bcommands\s*::|\b(?:crate|super)\s*::\s*commands\b|\buse\s+(?:crate|super)\s*::\s*\{[^;]*\bcommands\b/;
  const violations = files.filter((path) => {
    const source = readFileSync(join(rustRoot, path), "utf8").replace(/\/\*[^]*?\*\/|^\s*\/\/.*$/gm, "");
    return commandsPath.test(source);
  });

  expect(violations).toEqual([]);
});
