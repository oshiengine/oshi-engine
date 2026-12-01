// A dropped folder becomes one zip for POST /v1/avatars. Files are stored
// as they are (no compression): textures are already compressed, and the
// engine unpacks either way.

export interface ZipFile {
  path: string;
  data: Uint8Array;
}

let table: Uint32Array | null = null;

function crc32(b: Uint8Array): number {
  if (!table) {
    table = new Uint32Array(256);
    for (let n = 0; n < 256; n++) {
      let c = n;
      for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
      table[n] = c >>> 0;
    }
  }
  let c = 0xffffffff;
  for (let i = 0; i < b.length; i++) c = table[(c ^ b[i]) & 0xff] ^ (c >>> 8);
  return (c ^ 0xffffffff) >>> 0;
}

export function zipFiles(files: ZipFile[]): Blob {
  const enc = new TextEncoder();
  const parts: BlobPart[] = [];
  const central: Uint8Array[] = [];
  let offset = 0;
  for (const f of files) {
    const name = enc.encode(f.path);
    const crc = crc32(f.data);
    const local = new DataView(new ArrayBuffer(30));
    local.setUint32(0, 0x04034b50, true);
    local.setUint16(4, 20, true);
    // bit 11: the name is UTF-8
    local.setUint16(6, 0x0800, true);
    local.setUint32(14, crc, true);
    local.setUint32(18, f.data.length, true);
    local.setUint32(22, f.data.length, true);
    local.setUint16(26, name.length, true);
    parts.push(local.buffer, name, f.data as Uint8Array<ArrayBuffer>);
    const c = new DataView(new ArrayBuffer(46));
    c.setUint32(0, 0x02014b50, true);
    c.setUint16(4, 20, true);
    c.setUint16(6, 20, true);
    c.setUint16(8, 0x0800, true);
    c.setUint32(16, crc, true);
    c.setUint32(20, f.data.length, true);
    c.setUint32(24, f.data.length, true);
    c.setUint16(28, name.length, true);
    c.setUint32(42, offset, true);
    const row = new Uint8Array(46 + name.length);
    row.set(new Uint8Array(c.buffer), 0);
    row.set(name, 46);
    central.push(row);
    offset += 30 + name.length + f.data.length;
  }
  const size = central.reduce((n, r) => n + r.length, 0);
  const end = new DataView(new ArrayBuffer(22));
  end.setUint32(0, 0x06054b50, true);
  end.setUint16(8, files.length, true);
  end.setUint16(10, files.length, true);
  end.setUint32(12, size, true);
  end.setUint32(16, offset, true);
  return new Blob([...parts, ...(central as Uint8Array<ArrayBuffer>[]), end.buffer], { type: "application/zip" });
}

/** Every file under a dropped folder, with its path. */
async function walk(entry: FileSystemEntry, prefix: string, out: File[], paths: string[]): Promise<void> {
  if (entry.isFile) {
    const file = await new Promise<File>((res, rej) => (entry as FileSystemFileEntry).file(res, rej));
    out.push(file);
    paths.push(prefix + entry.name);
    return;
  }
  const reader = (entry as FileSystemDirectoryEntry).createReader();
  for (;;) {
    const batch = await new Promise<FileSystemEntry[]>((res, rej) => reader.readEntries(res, rej));
    if (!batch.length) break;
    for (const e of batch) await walk(e, `${prefix}${entry.name}/`, out, paths);
  }
}

/** What was dropped: one zip as it is, or files and folders zipped. */
export async function droppedUpload(dt: DataTransfer): Promise<{ body: Blob; name: string } | null> {
  const entries = [...dt.items].map((i) => i.webkitGetAsEntry?.()).filter((e): e is FileSystemEntry => Boolean(e));
  if (entries.length === 1 && entries[0].isFile && /\.zip$/i.test(entries[0].name)) {
    const f = dt.files[0];
    return { body: f, name: f.name.replace(/\.zip$/i, "") };
  }
  const files: File[] = [];
  const paths: string[] = [];
  for (const e of entries) await walk(e, "", files, paths);
  if (!files.length) return null;
  return { body: await zipList(files, paths), name: entries[0].name.replace(/\.[^.]+$/, "") };
}

/** Files from a folder picker (`webkitRelativePath`) as one zip. */
export async function pickedFolder(list: FileList): Promise<{ body: Blob; name: string } | null> {
  const files = [...list];
  if (!files.length) return null;
  const paths = files.map((f) => f.webkitRelativePath || f.name);
  return { body: await zipList(files, paths), name: paths[0].split("/")[0] };
}

async function zipList(files: File[], paths: string[]): Promise<Blob> {
  const out: ZipFile[] = [];
  for (let i = 0; i < files.length; i++) out.push({ path: paths[i], data: new Uint8Array(await files[i].arrayBuffer()) });
  return zipFiles(out);
}
