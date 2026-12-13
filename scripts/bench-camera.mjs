// Deterministic, header-only test files. These are not decodable camera images.
export function benchCamera(count, size, varied) {
  const name = (n) => 'DSC_' + String(n >> 1).padStart(5, '0') + (n % 2 ? '.JPG' : '.NEF');

  // A TIFF IFD with an ExifIFD pointer and DateTimeOriginal, optionally in JPEG APP1.
  // Fillers simulate the byte count of same-sized media without needing any user files.
  function mockFile(n) {
    // Keep source and exact repeats intact. Vary older files only to exercise
    // the usual case where file size can rule out hashing most of the library.
    const length = varied && n >= count ? size - 1 - (n % Math.floor(size / 2)) : size;
    const data = Buffer.alloc(length, n & 255);
    const tiff = Buffer.from(
      '49492a0008000000010069870400010000001a00000000000000010003900200140000002c00000000000000',
      'hex',
    );
    const jpeg = n % 2 === 1;
    const offset = jpeg ? 12 : 0;
    if (jpeg) {
      Buffer.from('ffd8ffe10048457869660000', 'hex').copy(data);
      data.writeUInt16BE(0xffd9, 76);
    }
    tiff.copy(data, offset);
    data.write('2026:12:06 12:00:00\0', offset + tiff.length, 'ascii');
    data.writeUInt32LE(n, 100);
    return data;
  }
  return { name, mockFile };
}
