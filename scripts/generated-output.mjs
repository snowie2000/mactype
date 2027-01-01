import fs from "node:fs";
import path from "node:path";

export function emitGeneratedFiles(root, outputs) {
  const args = process.argv.slice(2);
  if (args.some((arg) => arg !== "--check")) {
    throw new Error(`Usage: node ${path.relative(root, process.argv[1])} [--check]`);
  }
  for (const [output, content] of outputs) {
    const expected = content.replaceAll("\r\n", "\n");
    if (fs.existsSync(output) && fs.readFileSync(output, "utf8").replaceAll("\r\n", "\n") === expected) continue;
    if (args.includes("--check")) {
      throw new Error(`Generated output is stale: ${path.relative(root, output)}`);
    }
    fs.mkdirSync(path.dirname(output), { recursive: true });
    fs.writeFileSync(output, expected);
  }
}
