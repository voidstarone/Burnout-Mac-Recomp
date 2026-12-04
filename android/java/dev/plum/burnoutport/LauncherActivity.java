package dev.plum.burnoutport;

import android.app.Activity;
import android.app.NativeActivity;
import android.content.Intent;
import android.content.pm.PackageInfo;
import android.graphics.Color;
import android.graphics.Typeface;
import android.net.Uri;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.os.ParcelFileDescriptor;
import android.util.TypedValue;
import android.view.View;
import android.view.ViewGroup;
import android.widget.Button;
import android.widget.LinearLayout;
import android.widget.ProgressBar;
import android.widget.ScrollView;
import android.widget.TextView;

import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.InputStream;
import java.io.OutputStream;
import java.util.Locale;

/**
 * Bilingual (EN/DE) Launcher & importer for Burnout Paradise: The Ultimate Box (Clean-Room Lazy JIT).
 * Auto-extracts bundled LGPL Wine NLS tables, imports PC game data via SAF or ZIP64,
 * manages JIT & shader caches, and launches android.app.NativeActivity (libport_main.so).
 */
public class LauncherActivity extends Activity {
    private static final int PICK_FOLDER = 1, PICK_PACK = 2;

    private TextView status;
    private ProgressBar bar;
    private Button playBtn, importBtn, packBtn, clearJitBtn, clearShaderBtn;
    private GameImporter importer;
    private ParcelFileDescriptor packFd;
    private final Handler ui = new Handler(Looper.getMainLooper());

    private File filesDir() {
        File f = getExternalFilesDir(null);
        return f != null ? f : getFilesDir();
    }

    private File gameDir() { return new File(filesDir(), "BurnoutPR"); }
    private File nlsDir() { return new File(filesDir(), "nls"); }
    private File userDir() { return new File(getFilesDir(), "user"); }
    private File jitCacheDir() { return new File(userDir(), "jit_cache"); }
    private File shaderCacheDir() { return new File(userDir(), "port-shader-cache"); }

    private int dp(int v) {
        return (int) TypedValue.applyDimension(TypedValue.COMPLEX_UNIT_DIP, v, getResources().getDisplayMetrics());
    }

    private String versionName() {
        try {
            PackageInfo pi = getPackageManager().getPackageInfo(getPackageName(), 0);
            return pi.versionName != null ? pi.versionName : "0.2.0";
        } catch (Exception e) {
            return "0.2.0";
        }
    }

    private static long dirSize(File f) {
        if (f == null || !f.exists()) return 0L;
        if (f.isFile()) return f.length();
        File[] list = f.listFiles();
        if (list == null) return 0L;
        long s = 0L;
        for (File c : list) s += dirSize(c);
        return s;
    }

    private static void deleteRecursive(File f) {
        if (f == null || !f.exists()) return;
        File[] list = f.listFiles();
        if (list != null) for (File c : list) deleteRecursive(c);
        f.delete();
    }

    private void extractBundledNls() {
        File dir = nlsDir();
        dir.mkdirs();
        String[] names = { "c_1252.nls", "sortdefault.nls" };
        byte[] buf = new byte[65536];
        for (String name : names) {
            File out = new File(dir, name);
            if (out.isFile() && out.length() > 0) continue;
            try (InputStream in = getAssets().open("nls/" + name);
                 OutputStream os = new FileOutputStream(out)) {
                int n;
                while ((n = in.read(buf)) > 0) os.write(buf, 0, n);
            } catch (Exception ignored) {
            }
        }
    }

    private void updateCacheButtons() {
        long jBytes = dirSize(jitCacheDir());
        String jSz = jBytes <= 0L ? getString(R.string.status_cache_empty)
                : String.format(Locale.ROOT, "%.1f MB", jBytes / (1024.0 * 1024.0));
        clearJitBtn.setText(getString(R.string.btn_clear_jit_cache, jSz));
        clearJitBtn.setEnabled(jBytes > 0L);

        long sBytes = dirSize(shaderCacheDir());
        String sSz = sBytes <= 0L ? getString(R.string.status_cache_empty)
                : String.format(Locale.ROOT, "%.1f MB", sBytes / (1024.0 * 1024.0));
        clearShaderBtn.setText(getString(R.string.btn_clear_shader_cache, sSz));
        clearShaderBtn.setEnabled(sBytes > 0L);
    }

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        gameDir().mkdirs();
        userDir().mkdirs();
        extractBundledNls();

        LinearLayout col = new LinearLayout(this);
        col.setOrientation(LinearLayout.VERTICAL);
        col.setPadding(dp(32), dp(28), dp(32), dp(28));
        col.setBackgroundColor(Color.rgb(18, 22, 30));

        TextView title = new TextView(this);
        title.setText("BURNOUT PARADISE");
        title.setTextColor(Color.rgb(255, 136, 34));
        title.setTextSize(TypedValue.COMPLEX_UNIT_SP, 32);
        title.setTypeface(Typeface.DEFAULT_BOLD);
        col.addView(title);

        TextView sub = new TextView(this);
        sub.setText(getString(R.string.subtitle_lazy, versionName()));
        sub.setTextColor(Color.rgb(176, 188, 208));
        sub.setPadding(0, 0, 0, dp(18));
        col.addView(sub);

        status = new TextView(this);
        status.setTextColor(Color.rgb(235, 240, 248));
        status.setTextSize(TypedValue.COMPLEX_UNIT_SP, 15);
        status.setPadding(0, 0, 0, dp(12));
        col.addView(status);

        bar = new ProgressBar(this, null, android.R.attr.progressBarStyleHorizontal);
        bar.setMax(1000);
        bar.setVisibility(View.GONE);
        col.addView(bar, new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, dp(14)));

        LinearLayout row = new LinearLayout(this);
        row.setOrientation(LinearLayout.HORIZONTAL);
        row.setPadding(0, dp(12), 0, 0);

        playBtn = new Button(this);
        playBtn.setText(R.string.btn_play);
        playBtn.setOnClickListener(v -> startGame());

        importBtn = new Button(this);
        importBtn.setText(R.string.btn_import_folder);
        importBtn.setOnClickListener(v -> pickFolder());

        packBtn = new Button(this);
        packBtn.setText(R.string.btn_import_pack);
        packBtn.setOnClickListener(v -> pickPack());

        row.addView(playBtn, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 0.8f));
        row.addView(importBtn, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1.0f));
        row.addView(packBtn, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1.2f));
        col.addView(row);

        LinearLayout cacheRow = new LinearLayout(this);
        cacheRow.setOrientation(LinearLayout.HORIZONTAL);
        cacheRow.setPadding(0, dp(10), 0, 0);

        clearJitBtn = new Button(this);
        clearJitBtn.setOnClickListener(v -> {
            deleteRecursive(jitCacheDir());
            updateCacheButtons();
            status.setText(R.string.status_jit_cache_cleared);
        });
        clearShaderBtn = new Button(this);
        clearShaderBtn.setOnClickListener(v -> {
            deleteRecursive(shaderCacheDir());
            updateCacheButtons();
            status.setText(R.string.status_shader_cache_cleared);
        });
        cacheRow.addView(clearJitBtn, new LinearLayout.LayoutParams(ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT));
        LinearLayout.LayoutParams sp = new LinearLayout.LayoutParams(ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        sp.leftMargin = dp(10);
        cacheRow.addView(clearShaderBtn, sp);
        col.addView(cacheRow);

        TextView help = new TextView(this);
        help.setTextColor(Color.rgb(154, 166, 184));
        help.setTextSize(TypedValue.COMPLEX_UNIT_SP, 13);
        help.setPadding(0, dp(20), 0, 0);
        help.setText(getString(R.string.help_text, gameDir().getAbsolutePath(), userDir().getAbsolutePath()));
        col.addView(help);

        ScrollView sv = new ScrollView(this);
        sv.setFillViewport(true);
        sv.setBackgroundColor(Color.rgb(18, 22, 30));
        sv.addView(col);
        setContentView(sv);

        refresh();
    }

    @Override
    protected void onResume() {
        super.onResume();
        updateCacheButtons();
        if (importer == null) refresh();
    }

    private void refresh() {
        boolean ok = GameImporter.installed(gameDir());
        playBtn.setEnabled(ok);
        status.setText(ok ? R.string.status_data_found : R.string.status_no_data);
        updateCacheButtons();
    }

    private void startGame() {
        extractBundledNls();
        startActivity(new Intent(this, NativeActivity.class));
    }

    private void pickFolder() {
        Intent i = new Intent(Intent.ACTION_OPEN_DOCUMENT_TREE);
        i.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION);
        startActivityForResult(i, PICK_FOLDER);
    }

    private void pickPack() {
        Intent i = new Intent(Intent.ACTION_OPEN_DOCUMENT);
        i.addCategory(Intent.CATEGORY_OPENABLE);
        i.setType("*/*");
        i.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION);
        startActivityForResult(i, PICK_PACK);
    }

    private void setBusy(boolean busy) {
        playBtn.setEnabled(!busy && GameImporter.installed(gameDir()));
        importBtn.setEnabled(!busy);
        packBtn.setEnabled(!busy);
        clearJitBtn.setEnabled(!busy && dirSize(jitCacheDir()) > 0L);
        clearShaderBtn.setEnabled(!busy && dirSize(shaderCacheDir()) > 0L);
        bar.setVisibility(busy ? View.VISIBLE : View.GONE);
    }

    @Override
    protected void onActivityResult(int req, int res, Intent data) {
        super.onActivityResult(req, res, data);
        if (res != RESULT_OK || data == null || data.getData() == null) return;
        Uri uri = data.getData();
        if (req == PICK_FOLDER) {
            setBusy(true);
            importer = new GameImporter(this, gameDir(), (file, done, total, bps) -> ui.post(() -> {
                bar.setProgress(total > 0 ? (int) (done * 1000 / total) : 0);
                String rate = bps > 0 ? String.format(Locale.ROOT, " (%.0f MB/s)", bps / 1e6) : "";
                status.setText(getString(R.string.progress_copying, file, done / 1e9, total / 1e9, rate));
            }));
            final GameImporter imp = importer;
            new Thread(() -> {
                GameImporter.Result r = imp.importTree(uri);
                ui.post(() -> {
                    importer = null;
                    setBusy(false);
                    refresh();
                    status.setText(r.message);
                });
            }).start();
        } else if (req == PICK_PACK) {
            try {
                packFd = getContentResolver().openFileDescriptor(uri, "r");
                if (packFd == null) { status.setText(R.string.status_pack_unreadable); return; }
            } catch (Exception e) {
                status.setText(getString(R.string.status_pack_unreadable_err, e.getMessage()));
                return;
            }
            setBusy(true);
            importer = new GameImporter(this, gameDir(), (file, done, total, bps) -> ui.post(() -> {
                bar.setProgress(total > 0 ? (int) (done * 1000 / total) : 0);
                String rate = bps > 0 ? String.format(Locale.ROOT, " (%.0f MB/s)", bps / 1e6) : "";
                status.setText(getString(R.string.progress_extracting, file, done / 1e9, total / 1e9, rate));
            }));
            final GameImporter imp = importer;
            final ParcelFileDescriptor pfd = packFd;
            new Thread(() -> {
                GameImporter.Result r;
                try (FileInputStream fis = new FileInputStream(pfd.getFileDescriptor())) {
                    r = imp.extractPack(fis.getChannel());
                } catch (Exception e) {
                    r = new GameImporter.Result(false, getString(R.string.imp_extract_failed, e.getMessage()));
                } finally {
                    try { pfd.close(); } catch (Exception ignored) {}
                }
                final GameImporter.Result out = r;
                ui.post(() -> {
                    packFd = null;
                    importer = null;
                    setBusy(false);
                    refresh();
                    status.setText(out.message);
                });
            }).start();
        }
    }

    @Override
    protected void onDestroy() {
        if (importer != null) importer.cancel();
        super.onDestroy();
    }
}
