import { spawn } from "node:child_process";
import { mkdir, writeFile } from "node:fs/promises";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import openapiTS, { astToString } from "openapi-typescript";

const webDir = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const generatedDir = resolve(webDir, "src", "generated");

function runExportOpenApi() {
  return new Promise((resolvePromise, rejectPromise) => {
    const child = spawn(
      "cargo",
      [
        "run",
        "--quiet",
        "--manifest-path",
        "../server/Cargo.toml",
        "--bin",
        "export-openapi",
      ],
      {
        cwd: webDir,
        stdio: ["ignore", "pipe", "inherit"],
      },
    );

    const chunks = [];
    child.stdout.setEncoding("utf8");
    child.stdout.on("data", (chunk) => {
      chunks.push(chunk);
    });
    child.on("error", (error) => {
      rejectPromise(
        new Error(`failed to run cargo export-openapi: ${error.message}`),
      );
    });
    child.on("close", (code, signal) => {
      if (code !== 0) {
        const detail = signal ? `signal ${signal}` : `exit code ${code}`;
        rejectPromise(new Error(`export-openapi failed with ${detail}`));
        return;
      }
      resolvePromise(chunks.join(""));
    });
  });
}

const stdout = await runExportOpenApi();

let document;
try {
  document = JSON.parse(stdout);
} catch (error) {
  throw new Error(
    `export-openapi stdout was not valid JSON: ${error instanceof Error ? error.message : String(error)}`,
  );
}

// openapi-typescript accepts the parsed document in memory; no OpenAPI file is
// written to disk.
const ast = await openapiTS(document);
const generatedTypes = astToString(ast);

await mkdir(generatedDir, { recursive: true });
await writeFile(resolve(generatedDir, "openapi.d.ts"), generatedTypes, "utf8");
