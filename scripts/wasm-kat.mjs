// Runs the crypto known-answer tests inside WebAssembly (Node), proving the
// browser build computes exactly what the native build does.
// Usage: scripts/wasm-kat.sh
import { readFile } from "node:fs/promises";
const dir = process.argv[2];
const mod = await import(`${dir}/volery_core_wasm.js`);
await mod.default({ module_or_path: await readFile(`${dir}/volery_core_wasm_bg.wasm`) });
console.log(mod.runKats());
