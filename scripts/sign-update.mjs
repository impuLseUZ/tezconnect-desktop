// Signs a Windows installer as an update, so installed copies accept it.
//
//   UPDATE_SIGNING_KEY=<PEM> node scripts/sign-update.mjs <installer.exe> <version> <out.json>
//
// Writes the version, size, SHA-256 and signature; the website adds the download address
// and publishes them in latest.json ("installer"). The signed text must stay the same as
// in src-tauri/src/update/signed.rs. See docs/VERSIONS.md.
import { createHash, createPrivateKey, createPublicKey, sign } from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";

const [file, version, out] = process.argv.slice(2);
const key = process.env.UPDATE_SIGNING_KEY;
if (!file || !version || !out || !key) {
  console.error("usage: UPDATE_SIGNING_KEY=<PEM> node scripts/sign-update.mjs <installer.exe> <version> <out.json>");
  process.exit(1);
}

const privateKey = createPrivateKey(key);
const publicKey = createPublicKey(privateKey).export({ type: "spki", format: "der" }).subarray(-32).toString("hex");
const expected = readFileSync(new URL("../src-tauri/src/update/public-key.txt", import.meta.url), "utf8").trim();
// A signature of another key would be refused by every installed copy.
if (publicKey !== expected && !process.env.UPDATE_TEST_KEY) {
  console.error(`the key does not belong to public-key.txt (${publicKey} instead of ${expected})`);
  process.exit(1);
}

const bytes = readFileSync(file);
const sha256 = createHash("sha256").update(bytes).digest("hex");
const size = bytes.length;
const text = `tezconnect-update-v1\nwindows\n${version}\n${size}\n${sha256}\n`;
const signature = sign(null, Buffer.from(text), privateKey).toString("hex");
writeFileSync(out, JSON.stringify({ version, size, sha256, signature }, null, 2) + "\n");
console.log(`${file}: ${version}, ${size} bytes, sha256 ${sha256}`);
