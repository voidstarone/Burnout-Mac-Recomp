package dev.plum.burnoutport;

import android.content.ContentResolver;
import android.content.Context;
import android.database.Cursor;
import android.net.Uri;
import android.os.StatFs;
import android.provider.DocumentsContract;

import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.nio.channels.FileChannel;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.List;
import java.util.Locale;
import java.util.zip.Inflater;
import java.util.zip.InflaterInputStream;

/**
 * Copies the player's own Burnout Paradise: The Ultimate Box PC installation
 * into app storage, or unpacks a ZIP/ZIP64 data pack via FileChannel.
 */
final class GameImporter {
    interface Progress { void update(String file, long done, long total, long bytesPerSecond); }

    static final class Result {
        final boolean ok;
        final String message;
        Result(boolean ok, String message) { this.ok = ok; this.message = message; }
    }

    private final Context ctx;
    private final ContentResolver cr;
    private final File dest;
    private final Progress progress;
    private volatile boolean cancelled;
    private long done, total, t0, lastUi;
    private final byte[] buf = new byte[1 << 20];

    GameImporter(Context ctx, File dest, Progress progress) {
        this.ctx = ctx.getApplicationContext();
        this.cr = this.ctx.getContentResolver();
        this.dest = dest;
        this.progress = progress;
    }

    void cancel() { cancelled = true; }

    static boolean hasExe(File dir) {
        return new File(dir, "BurnoutParadise.exe").isFile()
                || new File(dir, "BurnoutPR.exe").isFile();
    }

    static boolean installed(File dir) {
        return hasExe(dir)
                && new File(dir, "GLOBALBACKDROPS.BNDL").isFile()
                && new File(dir, "VEHICLES").isDirectory();
    }

    static boolean skipped(String rel) {
        String l = rel.toLowerCase(Locale.ROOT).replace('\\', '/');
        return l.startsWith("directx/") || l.startsWith("support/") || l.endsWith(".part");
    }

    static long freeBytes(File dir) {
        dir.mkdirs();
        return new StatFs(dir.getAbsolutePath()).getAvailableBytes();
    }

    private static final class Doc { String id, rel; long size; }

    private Cursor children(Uri tree, String docId) {
        return cr.query(DocumentsContract.buildChildDocumentsUriUsingTree(tree, docId), new String[] {
                DocumentsContract.Document.COLUMN_DOCUMENT_ID,
                DocumentsContract.Document.COLUMN_DISPLAY_NAME,
                DocumentsContract.Document.COLUMN_MIME_TYPE,
                DocumentsContract.Document.COLUMN_SIZE
        }, null, null, null);
    }

    private String findRoot(Uri tree, String docId, int depth) {
        boolean hasExe = false, hasVehicles = false;
        List<String> dirs = new ArrayList<>();
        try (Cursor c = children(tree, docId)) {
            if (c == null) return null;
            while (c.moveToNext()) {
                String name = c.getString(1);
                String mime = c.getString(2);
                if (DocumentsContract.Document.MIME_TYPE_DIR.equals(mime)) {
                    if ("VEHICLES".equalsIgnoreCase(name)) hasVehicles = true;
                    dirs.add(c.getString(0));
                } else if ("BurnoutParadise.exe".equalsIgnoreCase(name)
                        || "BurnoutPR.exe".equalsIgnoreCase(name)) {
                    hasExe = true;
                }
            }
        }
        if (hasExe && hasVehicles) return docId;
        if (depth >= 2) return null;
        for (String d : dirs) {
            String r = findRoot(tree, d, depth + 1);
            if (r != null) return r;
        }
        return null;
    }

    private void list(Uri tree, String docId, String prefix, List<Doc> out) {
        try (Cursor c = children(tree, docId)) {
            if (c == null) return;
            while (c.moveToNext()) {
                String id = c.getString(0), name = c.getString(1), mime = c.getString(2);
                String rel = prefix.isEmpty() ? name : prefix + "/" + name;
                if (DocumentsContract.Document.MIME_TYPE_DIR.equals(mime)) {
                    if (!skipped(rel + "/")) list(tree, id, rel, out);
                } else if (!skipped(rel)) {
                    Doc d = new Doc();
                    d.id = id;
                    d.rel = rel;
                    d.size = Math.max(0L, c.getLong(3));
                    out.add(d);
                    total += d.size;
                }
            }
        }
    }

    private void tick(String file) {
        long now = System.currentTimeMillis();
        if (now - lastUi < 100 && done < total) return;
        lastUi = now;
        long dt = Math.max(1L, now - t0);
        progress.update(file, done, total, done * 1000L / dt);
    }

    Result importTree(Uri tree) {
        try {
            String root = findRoot(tree, DocumentsContract.getTreeDocumentId(tree), 0);
            if (root == null) return new Result(false, ctx.getString(R.string.imp_missing_exe));
            List<Doc> files = new ArrayList<>();
            total = 0; done = 0;
            list(tree, root, "", files);
            long free = freeBytes(dest);
            if (free < total + (128L << 20)) {
                return new Result(false, ctx.getString(R.string.imp_low_space, total / 1e9, free / 1e9));
            }
            t0 = System.currentTimeMillis();
            for (Doc d : files) {
                if (cancelled) return new Result(false, ctx.getString(R.string.imp_cancelled));
                File out = new File(dest, d.rel);
                if (out.isFile() && out.length() == d.size && d.size > 0) {
                    done += d.size; tick(d.rel); continue;
                }
                out.getParentFile().mkdirs();
                File part = new File(out.getPath() + ".part");
                Uri uri = DocumentsContract.buildDocumentUriUsingTree(tree, d.id);
                try (InputStream in = cr.openInputStream(uri); OutputStream os = new FileOutputStream(part)) {
                    int n;
                    while ((n = in.read(buf)) > 0) {
                        if (cancelled) { part.delete(); return new Result(false, ctx.getString(R.string.imp_cancelled)); }
                        os.write(buf, 0, n);
                        done += n;
                        tick(d.rel);
                    }
                }
                if (!part.renameTo(out)) { part.delete(); throw new IOException(ctx.getString(R.string.imp_write_failed, d.rel)); }
            }
            return new Result(true, ctx.getString(R.string.imp_done, files.size(), done / 1e9));
        } catch (Exception e) {
            return new Result(false, ctx.getString(R.string.imp_failed, e.getMessage()));
        }
    }

    private static final class ZipEntryInfo {
        String name;
        int method;
        long compSize, uncompSize, localOff;
    }

    private void readFully(FileChannel ch, long pos, ByteBuffer bb) throws IOException {
        bb.clear();
        long p = pos;
        while (bb.hasRemaining()) {
            int n = ch.read(bb, p);
            if (n < 0) throw new IOException(ctx.getString(R.string.imp_zip_eof));
            p += n;
        }
        bb.flip();
    }

    private List<ZipEntryInfo> readZipDirectory(FileChannel ch) throws IOException {
        long size = ch.size();
        if (size < 22) throw new IOException(ctx.getString(R.string.imp_zip_too_small));
        int tailLen = (int) Math.min(size, 65557L);
        ByteBuffer tail = ByteBuffer.allocate(tailLen).order(ByteOrder.LITTLE_ENDIAN);
        readFully(ch, size - tailLen, tail);
        int eocd = -1;
        for (int i = tailLen - 22; i >= 0; i--) {
            if (tail.getInt(i) == 0x06054b50) { eocd = i; break; }
        }
        if (eocd < 0) throw new IOException(ctx.getString(R.string.imp_zip_no_cd));
        long cdSize = tail.getInt(eocd + 12) & 0xffffffffL;
        long cdOff = tail.getInt(eocd + 16) & 0xffffffffL;
        if (cdSize == 0xffffffffL || cdOff == 0xffffffffL) {
            int loc = eocd - 20;
            if (loc < 0 || tail.getInt(loc) != 0x07064b50) throw new IOException(ctx.getString(R.string.imp_zip_bad_z64));
            long z64Off = tail.getLong(loc + 8);
            ByteBuffer z64 = ByteBuffer.allocate(56).order(ByteOrder.LITTLE_ENDIAN);
            readFully(ch, z64Off, z64);
            if (z64.getInt(0) != 0x06064b50) throw new IOException(ctx.getString(R.string.imp_zip_bad_z64));
            cdSize = z64.getLong(40);
            cdOff = z64.getLong(48);
        }
        if (cdSize > 64L << 20) throw new IOException(ctx.getString(R.string.imp_zip_cd_too_large, cdSize));
        ByteBuffer cd = ByteBuffer.allocate((int) cdSize).order(ByteOrder.LITTLE_ENDIAN);
        readFully(ch, cdOff, cd);
        List<ZipEntryInfo> entries = new ArrayList<>();
        int p = 0;
        while (p + 46 <= cdSize) {
            if (cd.getInt(p) != 0x02014b50) throw new IOException(ctx.getString(R.string.imp_zip_bad_entry, p));
            int method = cd.getShort(p + 10) & 0xffff;
            long comp = cd.getInt(p + 20) & 0xffffffffL;
            long uncomp = cd.getInt(p + 24) & 0xffffffffL;
            int nlen = cd.getShort(p + 28) & 0xffff;
            int xlen = cd.getShort(p + 30) & 0xffff;
            int clen = cd.getShort(p + 32) & 0xffff;
            long loff = cd.getInt(p + 42) & 0xffffffffL;
            byte[] nb = new byte[nlen];
            cd.position(p + 46);
            cd.get(nb);
            String name = new String(nb, StandardCharsets.UTF_8).replace('\\', '/');
            int xp = p + 46 + nlen, xend = xp + xlen;
            while (xp + 4 <= xend) {
                int tag = cd.getShort(xp) & 0xffff;
                int sz = cd.getShort(xp + 2) & 0xffff;
                if (tag == 0x0001) {
                    int q = xp + 4;
                    if (uncomp == 0xffffffffL && q + 8 <= xp + 4 + sz) { uncomp = cd.getLong(q); q += 8; }
                    if (comp == 0xffffffffL && q + 8 <= xp + 4 + sz) { comp = cd.getLong(q); q += 8; }
                    if (loff == 0xffffffffL && q + 8 <= xp + 4 + sz) { loff = cd.getLong(q); }
                }
                xp += 4 + sz;
            }
            p += 46 + nlen + xlen + clen;
            if (name.endsWith("/") || name.contains("..")) continue;
            ZipEntryInfo zi = new ZipEntryInfo();
            zi.name = name; zi.method = method; zi.compSize = comp; zi.uncompSize = uncomp; zi.localOff = loff;
            entries.add(zi);
        }
        return entries;
    }

    private static final class ChannelSliceInputStream extends InputStream {
        private final FileChannel ch;
        private long pos, rem;
        ChannelSliceInputStream(FileChannel ch, long start, long len) { this.ch = ch; this.pos = start; this.rem = len; }
        @Override public int read() throws IOException {
            byte[] b = new byte[1];
            return read(b, 0, 1) < 0 ? -1 : (b[0] & 0xff);
        }
        @Override public int read(byte[] b, int off, int len) throws IOException {
            if (rem <= 0) return -1;
            int want = (int) Math.min(len, rem);
            int n = ch.read(ByteBuffer.wrap(b, off, want), pos);
            if (n <= 0) return -1;
            pos += n; rem -= n;
            return n;
        }
    }

    Result extractPack(FileChannel ch) {
        try {
            List<ZipEntryInfo> raw = readZipDirectory(ch);
            // Strip optional leading folder prefix if BurnoutParadise.exe lives inside one folder
            String stripPrefix = "";
            for (ZipEntryInfo z : raw) {
                String low = z.name.toLowerCase(Locale.ROOT);
                if (low.equals("burnoutparadise.exe") || low.equals("burnoutpr.exe")) { stripPrefix = ""; break; }
                int idx = low.lastIndexOf("/burnoutparadise.exe");
                if (idx < 0) idx = low.lastIndexOf("/burnoutpr.exe");
                if (idx >= 0) { stripPrefix = z.name.substring(0, idx + 1); break; }
            }
            List<ZipEntryInfo> entries = new ArrayList<>();
            boolean foundExe = false;
            total = 0; done = 0;
            for (ZipEntryInfo z : raw) {
                if (!stripPrefix.isEmpty()) {
                    if (!z.name.startsWith(stripPrefix)) continue;
                    z.name = z.name.substring(stripPrefix.length());
                }
                if (z.name.isEmpty() || skipped(z.name)) continue;
                String low = z.name.toLowerCase(Locale.ROOT);
                if (low.equals("burnoutparadise.exe") || low.equals("burnoutpr.exe")) foundExe = true;
                entries.add(z);
                total += z.uncompSize;
            }
            if (!foundExe) return new Result(false, ctx.getString(R.string.imp_pack_no_exe));
            long free = freeBytes(dest);
            if (free < total + (128L << 20)) {
                return new Result(false, ctx.getString(R.string.imp_low_space_extract, total / 1e9, free / 1e9));
            }
            t0 = System.currentTimeMillis();
            ByteBuffer lhdr = ByteBuffer.allocate(30).order(ByteOrder.LITTLE_ENDIAN);
            for (ZipEntryInfo z : entries) {
                if (cancelled) return new Result(false, ctx.getString(R.string.imp_extract_cancelled));
                File out = new File(dest, z.name);
                if (out.isFile() && out.length() == z.uncompSize && z.uncompSize > 0) {
                    done += z.uncompSize; tick(z.name); continue;
                }
                readFully(ch, z.localOff, lhdr);
                if (lhdr.getInt(0) != 0x04034b50) throw new IOException(ctx.getString(R.string.imp_zip_bad_local, z.name));
                int ln = lhdr.getShort(26) & 0xffff, lx = lhdr.getShort(28) & 0xffff;
                long dataOff = z.localOff + 30L + ln + lx;
                out.getParentFile().mkdirs();
                File part = new File(out.getPath() + ".part");
                InputStream slice = new ChannelSliceInputStream(ch, dataOff, z.compSize);
                InputStream in;
                if (z.method == 0) in = slice;
                else if (z.method == 8) in = new InflaterInputStream(slice, new Inflater(true), 65536);
                else throw new IOException(ctx.getString(R.string.imp_zip_bad_method, z.method, z.name));
                try (InputStream src = in; OutputStream os = new FileOutputStream(part)) {
                    int n;
                    while ((n = src.read(buf)) > 0) {
                        if (cancelled) { part.delete(); return new Result(false, ctx.getString(R.string.imp_extract_cancelled)); }
                        os.write(buf, 0, n);
                        done += n;
                        tick(z.name);
                    }
                }
                if (!part.renameTo(out)) { part.delete(); throw new IOException(ctx.getString(R.string.imp_write_failed, z.name)); }
            }
            return new Result(true, ctx.getString(R.string.imp_pack_done, done / 1e9));
        } catch (Exception e) {
            return new Result(false, ctx.getString(R.string.imp_extract_failed, e.getMessage()));
        }
    }
}
