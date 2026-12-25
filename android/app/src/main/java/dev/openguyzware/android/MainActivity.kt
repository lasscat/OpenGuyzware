package dev.openguyzware.android

import android.app.AlertDialog
import android.content.Intent
import android.net.Uri
import android.os.Bundle
import android.widget.Toast
import androidx.activity.result.contract.ActivityResultContracts
import androidx.annotation.Keep
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import androidx.documentfile.provider.DocumentFile
import com.google.androidgamesdk.GameActivity
import java.io.File
import java.io.FileOutputStream
import java.util.concurrent.Executors

/**
 * Android GameActivity host for OpenGuyzware (`libogw_android.so`).
 *
 * Responsibilities:
 * - Configures immersive landscape fullscreen presentation.
 * - Provides Android Storage Access Framework (SAF) pickers for `.iso` disc images, extracted UMD
 *   folders, optional Disc 2 attachments, loose-file mod/translation override directories, and
 *   custom `.ttf`/`.otf` fonts.
 * - Stores JSON save slots, `160x90` PNG thumbnails, `android_session.json`, and shared cross-disc
 *   `system.json` inside app-local `filesDir/saves`.
 * - Bridges disc/mod/font configuration, library picker requests, and native `MediaCodec` `.pmf`
 *   cutscene playback with the Rust `ogw-android` runtime via JNI.
 */
class MainActivity : GameActivity() {

    companion object {
        private const val PREFS_NAME = "ogw_android_prefs"
        private const val KEY_DISC1_PATH = "disc1_path"
        private const val KEY_DISC2_PATH = "disc2_path"
        private const val KEY_OVERRIDE_DIR = "override_dir"
        private const val KEY_CUSTOM_FONT_PATH = "custom_font_path"

        init {
            System.loadLibrary("ogw_android")
        }

        @JvmStatic
        external fun nativeSetLaunchPaths(disc1Path: String, disc2Path: String, saveDir: String)

        @JvmStatic
        external fun nativeSetDisc2Path(disc2Path: String)

        @JvmStatic
        external fun nativeSetOverrideDir(overrideDir: String)

        @JvmStatic
        external fun nativeSetCustomFont(fontPath: String)

        @JvmStatic
        external fun nativeOpenLibraryPicker()

        @JvmStatic
        external fun nativeTriggerDiscSwitch()

        @JvmStatic
        external fun nativeOnMovieFinished(completed: Boolean)
    }

    private val ioExecutor = Executors.newSingleThreadExecutor()

    @Volatile
    private var activeMoviePlayer: PmfMediaCodecPlayer? = null

    @Volatile
    private var moviePausedByLifecycle: Boolean = false

    private val pickDisc1Iso =
        registerForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
            if (uri != null) {
                stageIsoAndLaunch(uri, isDisc2 = false)
            }
        }

    private val pickDisc2Iso =
        registerForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
            if (uri != null) {
                stageIsoAndLaunch(uri, isDisc2 = true)
            }
        }

    private val pickUmdFolder =
        registerForActivityResult(ActivityResultContracts.OpenDocumentTree()) { treeUri ->
            if (treeUri != null) {
                stageUmdFolderAndLaunch(treeUri)
            }
        }

    private val pickOverrideFolder =
        registerForActivityResult(ActivityResultContracts.OpenDocumentTree()) { treeUri ->
            if (treeUri != null) {
                stageOverrideFolderAndApply(treeUri)
            }
        }

    private val pickCustomFont =
        registerForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
            if (uri != null) {
                stageCustomFontAndApply(uri)
            }
        }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableImmersiveFullscreen()

        val saveDir = appSaveDir().absolutePath
        val prefs = getSharedPreferences(PREFS_NAME, MODE_PRIVATE)
        val savedDisc1 = prefs.getString(KEY_DISC1_PATH, null)
        val savedDisc2 = prefs.getString(KEY_DISC2_PATH, "") ?: ""
        val savedOverride = prefs.getString(KEY_OVERRIDE_DIR, "") ?: ""
        val savedFont = prefs.getString(KEY_CUSTOM_FONT_PATH, "") ?: ""

        if (savedDisc1 != null && File(savedDisc1).exists()) {
            val validDisc2 = if (savedDisc2.isNotEmpty() && File(savedDisc2).exists()) {
                savedDisc2
            } else {
                ""
            }
            nativeSetLaunchPaths(savedDisc1, validDisc2, saveDir)
            if (savedOverride.isNotEmpty() && File(savedOverride).isDirectory) {
                nativeSetOverrideDir(savedOverride)
            }
            if (savedFont.isNotEmpty() && File(savedFont).isFile) {
                nativeSetCustomFont(savedFont)
            }
        } else {
            showLibraryPickerDialog()
        }
    }

    override fun onWindowFocusChanged(hasFocus: Boolean) {
        super.onWindowFocusChanged(hasFocus)
        if (hasFocus) {
            enableImmersiveFullscreen()
        }
    }

    override fun onPause() {
        activeMoviePlayer?.let { player ->
            if (!player.isPaused()) {
                moviePausedByLifecycle = true
                player.pause()
            }
        }
        super.onPause()
    }

    override fun onResume() {
        super.onResume()
        if (moviePausedByLifecycle) {
            moviePausedByLifecycle = false
            activeMoviePlayer?.resume()
        }
    }

    override fun onDestroy() {
        stopPmfMovieFromNative()
        ioExecutor.shutdownNow()
        super.onDestroy()
    }

    /** Invoked from Rust (`ogw-android`) when the user selects "Game Library" in the native UI. */
    @Keep
    fun openLibraryPickerFromNative() {
        showLibraryPickerDialog()
    }

    /**
     * Invoked from Rust (`ogw-android`) to play a demuxed `.pmf` or `.usm` cutscene (`OGWV`
     * video stream + optional `.wav` PCM16 or Sony OpenMG `EA3` `.oma` audio) via Android's
     * native `MediaCodec` + `AudioTrack`.
     */
    @Keep
    fun startPmfMovieFromNative(
        videoPath: String,
        audioPath: String,
        width: Int,
        height: Int,
        volume: Float,
    ) {
        runOnUiThread {
            moviePausedByLifecycle = false
            activeMoviePlayer?.stop(completed = true)
            val player = PmfMediaCodecPlayer(
                activity = this,
                videoPacketsPath = videoPath,
                audioPath = audioPath,
                videoWidth = width,
                videoHeight = height,
                volume = volume,
            ) { completed ->
                moviePausedByLifecycle = false
                activeMoviePlayer = null
                nativeOnMovieFinished(completed)
                enableImmersiveFullscreen()
            }
            activeMoviePlayer = player
            player.start()
        }
    }

    /** Invoked from Rust (`ogw-android`) on pause/destroy to halt any active cutscene cleanly. */
    @Keep
    fun stopPmfMovieFromNative() {
        moviePausedByLifecycle = false
        val player = activeMoviePlayer
        activeMoviePlayer = null
        player?.stop(completed = true)
    }

    private fun appSaveDir(): File {
        return File(filesDir, "saves").apply { mkdirs() }
    }

    private fun appDiscStageDir(): File {
        return File(filesDir, "discs").apply { mkdirs() }
    }

    private fun appOverrideStageDir(): File {
        return File(filesDir, "overrides").apply { mkdirs() }
    }

    private fun appFontStageDir(): File {
        return File(filesDir, "fonts").apply { mkdirs() }
    }

    private fun enableImmersiveFullscreen() {
        WindowCompat.setDecorFitsSystemWindows(window, false)
        val controller = WindowInsetsControllerCompat(window, window.decorView)
        controller.hide(WindowInsetsCompat.Type.systemBars())
        controller.systemBarsBehavior =
            WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
    }

    private fun showLibraryPickerDialog() {
        runOnUiThread {
            AlertDialog.Builder(this)
                .setTitle(R.string.picker_title)
                .setItems(
                    arrayOf(
                        getString(R.string.picker_open_iso),
                        getString(R.string.picker_open_folder),
                        getString(R.string.picker_open_disc2),
                        getString(R.string.picker_switch_disc),
                        getString(R.string.picker_select_override),
                        getString(R.string.picker_select_font),
                        getString(R.string.picker_clear_mods),
                    ),
                ) { _, which ->
                    when (which) {
                        0 -> pickDisc1Iso.launch(arrayOf("application/octet-stream", "*/*"))
                        1 -> pickUmdFolder.launch(null)
                        2 -> pickDisc2Iso.launch(arrayOf("application/octet-stream", "*/*"))
                        3 -> nativeTriggerDiscSwitch()
                        4 -> pickOverrideFolder.launch(null)
                        5 -> pickCustomFont.launch(
                            arrayOf("font/ttf", "font/otf", "application/octet-stream", "*/*"),
                        )
                        6 -> clearOverridesAndCustomFont()
                    }
                }
                .setCancelable(true)
                .show()
        }
    }

    private fun clearOverridesAndCustomFont() {
        val prefs = getSharedPreferences(PREFS_NAME, MODE_PRIVATE)
        prefs.edit()
            .remove(KEY_OVERRIDE_DIR)
            .remove(KEY_CUSTOM_FONT_PATH)
            .apply()
        nativeSetOverrideDir("")
        nativeSetCustomFont("")
        Toast.makeText(this, getString(R.string.toast_mods_cleared), Toast.LENGTH_SHORT).show()
    }

    /**
     * Streams a SAF-selected `.iso` document into app-local storage so `ogw-vfs` can perform
     * zero-copy random-access ISO9660 sector reads without loading the disc into RAM.
     */
    private fun stageIsoAndLaunch(uri: Uri, isDisc2: Boolean) {
        try {
            contentResolver.takePersistableUriPermission(
                uri,
                Intent.FLAG_GRANT_READ_URI_PERMISSION,
            )
        } catch (_: SecurityException) {
            // Provider did not grant persistable permission; one-shot copy still succeeds.
        }

        Toast.makeText(
            this,
            if (isDisc2) "Staging Disc 2 ISO..." else "Staging Disc 1 ISO...",
            Toast.LENGTH_SHORT,
        ).show()

        ioExecutor.execute {
            try {
                val targetName = if (isDisc2) "disc2.iso" else "disc1.iso"
                val dest = File(appDiscStageDir(), targetName)
                val tmp = File(appDiscStageDir(), "$targetName.tmp")
                contentResolver.openInputStream(uri)?.use { input ->
                    FileOutputStream(tmp).use { output ->
                        val buffer = ByteArray(256 * 1024)
                        while (true) {
                            val read = input.read(buffer)
                            if (read <= 0) break
                            output.write(buffer, 0, read)
                        }
                    }
                } ?: error("Unable to open SAF stream for $uri")

                if (dest.exists()) dest.delete()
                tmp.renameTo(dest)

                val prefs = getSharedPreferences(PREFS_NAME, MODE_PRIVATE)
                val saveDir = appSaveDir().absolutePath
                if (isDisc2) {
                    prefs.edit().putString(KEY_DISC2_PATH, dest.absolutePath).apply()
                    nativeSetDisc2Path(dest.absolutePath)
                } else {
                    prefs.edit().putString(KEY_DISC1_PATH, dest.absolutePath).apply()
                    val existingDisc2 = prefs.getString(KEY_DISC2_PATH, "") ?: ""
                    nativeSetLaunchPaths(dest.absolutePath, existingDisc2, saveDir)
                    replayPersistedMods(prefs)
                }
            } catch (e: Exception) {
                runOnUiThread {
                    Toast.makeText(this, "Failed to load ISO: ${e.message}", Toast.LENGTH_LONG)
                        .show()
                }
            }
        }
    }

    /**
     * Recursively stages an extracted UMD directory selected via `ACTION_OPEN_DOCUMENT_TREE`.
     */
    private fun stageUmdFolderAndLaunch(treeUri: Uri) {
        Toast.makeText(this, "Staging extracted UMD folder...", Toast.LENGTH_SHORT).show()
        ioExecutor.execute {
            try {
                val rootDoc = DocumentFile.fromTreeUri(this, treeUri)
                    ?: error("Invalid SAF directory tree")
                val destRoot = File(appDiscStageDir(), "disc1_umd")
                if (destRoot.exists()) destRoot.deleteRecursively()
                destRoot.mkdirs()
                copyDocumentTree(rootDoc, destRoot)

                val prefs = getSharedPreferences(PREFS_NAME, MODE_PRIVATE)
                prefs.edit().putString(KEY_DISC1_PATH, destRoot.absolutePath).apply()
                val existingDisc2 = prefs.getString(KEY_DISC2_PATH, "") ?: ""
                nativeSetLaunchPaths(destRoot.absolutePath, existingDisc2, appSaveDir().absolutePath)
                replayPersistedMods(prefs)
            } catch (e: Exception) {
                runOnUiThread {
                    Toast.makeText(
                        this,
                        "Failed to load UMD folder: ${e.message}",
                        Toast.LENGTH_LONG,
                    ).show()
                }
            }
        }
    }

    /**
     * Stages a SAF-selected loose-file mod / fan-translation override directory (`ogw_strings.json`
     * + replacement assets) and passes its app-local path into `ogw-android` via `nativeSetOverrideDir`.
     */
    private fun stageOverrideFolderAndApply(treeUri: Uri) {
        Toast.makeText(this, "Staging mod / translation folder...", Toast.LENGTH_SHORT).show()
        ioExecutor.execute {
            try {
                val rootDoc = DocumentFile.fromTreeUri(this, treeUri)
                    ?: error("Invalid SAF mod directory tree")
                val safeName = (rootDoc.name ?: "mod_override")
                    .replace(Regex("[^A-Za-z0-9._-]"), "_")
                    .ifBlank { "mod_override" }
                val destRoot = File(appOverrideStageDir(), safeName)
                if (destRoot.exists()) destRoot.deleteRecursively()
                destRoot.mkdirs()
                copyDocumentTree(rootDoc, destRoot)

                val prefs = getSharedPreferences(PREFS_NAME, MODE_PRIVATE)
                prefs.edit().putString(KEY_OVERRIDE_DIR, destRoot.absolutePath).apply()
                nativeSetOverrideDir(destRoot.absolutePath)
                runOnUiThread {
                    Toast.makeText(
                        this,
                        "Applied mod/translation folder: $safeName",
                        Toast.LENGTH_SHORT,
                    ).show()
                }
            } catch (e: Exception) {
                runOnUiThread {
                    Toast.makeText(
                        this,
                        "Failed to load mod folder: ${e.message}",
                        Toast.LENGTH_LONG,
                    ).show()
                }
            }
        }
    }

    /**
     * Stages a SAF-selected custom `.ttf` / `.otf` / `.ttc` font file and applies it immediately
     * via `nativeSetCustomFont`.
     */
    private fun stageCustomFontAndApply(uri: Uri) {
        Toast.makeText(this, "Staging custom font...", Toast.LENGTH_SHORT).show()
        ioExecutor.execute {
            try {
                val origName = DocumentFile.fromSingleUri(this, uri)?.name ?: "custom_font.ttf"
                val safeName = origName
                    .replace(Regex("[^A-Za-z0-9._-]"), "_")
                    .ifBlank { "custom_font.ttf" }
                val dest = File(appFontStageDir(), safeName)
                val tmp = File(appFontStageDir(), "$safeName.tmp")
                contentResolver.openInputStream(uri)?.use { input ->
                    FileOutputStream(tmp).use { output ->
                        input.copyTo(output, bufferSize = 64 * 1024)
                    }
                } ?: error("Unable to read custom font stream")
                if (dest.exists()) dest.delete()
                tmp.renameTo(dest)

                val prefs = getSharedPreferences(PREFS_NAME, MODE_PRIVATE)
                prefs.edit().putString(KEY_CUSTOM_FONT_PATH, dest.absolutePath).apply()
                nativeSetCustomFont(dest.absolutePath)
                runOnUiThread {
                    Toast.makeText(
                        this,
                        "Loaded custom font: $safeName",
                        Toast.LENGTH_SHORT,
                    ).show()
                }
            } catch (e: Exception) {
                runOnUiThread {
                    Toast.makeText(
                        this,
                        "Failed to load custom font: ${e.message}",
                        Toast.LENGTH_LONG,
                    ).show()
                }
            }
        }
    }

    private fun replayPersistedMods(prefs: android.content.SharedPreferences) {
        val savedOverride = prefs.getString(KEY_OVERRIDE_DIR, "") ?: ""
        if (savedOverride.isNotEmpty() && File(savedOverride).isDirectory) {
            nativeSetOverrideDir(savedOverride)
        }
        val savedFont = prefs.getString(KEY_CUSTOM_FONT_PATH, "") ?: ""
        if (savedFont.isNotEmpty() && File(savedFont).isFile) {
            nativeSetCustomFont(savedFont)
        }
    }

    private fun copyDocumentTree(src: DocumentFile, dstDir: File) {
        for (child in src.listFiles()) {
            val name = child.name ?: continue
            if (child.isDirectory) {
                val sub = File(dstDir, name).apply { mkdirs() }
                copyDocumentTree(child, sub)
            } else if (child.isFile) {
                val outFile = File(dstDir, name)
                contentResolver.openInputStream(child.uri)?.use { input ->
                    FileOutputStream(outFile).use { output ->
                        input.copyTo(output, bufferSize = 128 * 1024)
                    }
                }
            }
        }
    }
}
