// Zips as others make them, and as nobody should. What an entry says about
// itself can be set to something else than it is.
import { crc32, deflateRawSync } from 'node:zlib';

const LOCAL = 0x04034b50;
const LISTED = 0x02014b50;
const END = 0x06054b50;
const DESCRIPTOR = 0x08074b50;

/** `numbers` of 2 or 4 bytes each, as `[size, number]`. */
function record(numbers) {
  const bytes = Buffer.alloc(numbers.reduce((sum, [size]) => sum + size, 0));
  let at = 0;
  for (const [size, number] of numbers) at = bytes.writeUIntLE(number, at, size);
  return bytes;
}

/**
 * A zip with `entries`, in this order. Each has a `name`, a text or bytes, and
 * `content`, the same. `isDeflated` packs it. `says` is what the list says in the
 * place of `flags`, `method`, `crc`, `packed`, `size` or `offset`. With
 * `isStreamed` its sizes are behind it and not ahead, and `extra` is what some
 * programs write besides. `count` and `comment` are for the end of the zip.
 */
export function pack(entries, { count = entries.length, comment = '' } = {}) {
  const parts = [];
  const list = [];
  let at = 0;
  const put = (...some) => {
    parts.push(...some);
    at += some.reduce((sum, it) => sum + it.length, 0);
  };
  for (const { name, content = '', isDeflated, isStreamed, extra = '', says = {} } of entries) {
    const [called, bytes, more] = [name, content, extra].map((it) => Buffer.from(it));
    const data = isDeflated ? deflateRawSync(bytes) : bytes;
    const it = {
      flags: isStreamed ? 8 : 0,
      method: isDeflated ? 8 : 0,
      crc: crc32(bytes),
      packed: data.length,
      size: bytes.length,
      offset: at,
      ...says,
    };
    const of = ({ flags, method, crc, packed, size }) => [
      ...[flags, method, 0, 0].map((number) => [2, number]),
      ...[crc, packed, size].map((number) => [4, number]),
      ...[called.length, more.length].map((number) => [2, number]),
    ];
    const ahead = isStreamed ? { ...it, crc: 0, packed: 0, size: 0 } : it;
    put(record([[4, LOCAL], [2, 20], ...of(ahead)]), called, more, data);
    if (isStreamed) {
      put(record([DESCRIPTOR, it.crc, it.packed, it.size].map((number) => [4, number])));
    }
    const rest = [
      [2, 0],
      [2, 0],
      [2, 0],
      [4, 0],
      [4, it.offset],
    ];
    list.push(record([[4, LISTED], [2, 20], [2, 20], ...of(it), ...rest]), called, more);
  }
  const listed = Buffer.concat(list);
  const said = Buffer.from(comment);
  const end = [
    [4, END],
    [2, 0],
    [2, 0],
    [2, count],
    [2, count],
    [4, listed.length],
    [4, at],
  ];
  put(listed, record([...end, [2, said.length]]), said);
  return Buffer.concat(parts);
}
