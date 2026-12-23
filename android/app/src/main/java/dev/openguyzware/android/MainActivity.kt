package dev.openguyzware.android

import android.app.AlertDialog
import android.content.Intent
import android.net.Uri
import android.os.Bundle
import android.widget.Toast
import androidx.activity.result.contract.ActivityResultContracts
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
 * - Provides Android Storage Access Framework (SAF) pickers for `.iso` disc images and extracted
 *   UMD folders (plus optional Disc 2 attachment for multi-disc titles like *Oreimo Tsuzuku*).
 * - Stores JSON save slots & shared cross-disc `system.json` inside app-local `filesDir/saves`.
 * - Bridges disc paths & disc-switch actions into the Rust `ogw-android` native runtime via JNI.
 */
class MainActivity : GameActivity() {

    companion object {
        private const val PREFS_NAME = "ogw_android_prefs"
        private const val KEY_DISC1_PATH = "disc1_path"
        private const val KEY_DISC2_PATH = "disc2_path"

        init {
            System.loadLibrary("ogw_android")
        }

        @JvmStatic
        external fun nativeSetLaunchPaths(disc1Path: String, disc2Path: String, saveDir: String)

        @JvmStatic
        external fun nativeSetDisc2Path(disc2Path: String)

        @JvmStatic
        external fun nativeTriggerDiscSwitch()
    }

    private val ioExecutor = Executors.newSingleThreadExecutor()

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

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableImmersiveFullscreen()

        val saveDir = appSaveDir().absolutePath
        val prefs = getSharedPreferences(PREFS_NAME, MODE_PRIVATE)
        val savedDisc1 = prefs.getString(KEY_DISC1_PATH, null)
        val savedDisc2 = prefs.getString(KEY_DISC2_PATH, "") ?: ""

        if (savedDisc1 != null && File(savedDisc1).exists()) {
            val validDisc2 = if (savedDisc2.isNotEmpty() && File(savedDisc2).exists()) {
                savedDisc2
            } else {
                ""
            }
            nativeSetLaunchPaths(savedDisc1, validDisc2, saveDir)
        } else {
            showDiscPickerDialog()
        }
    }

    override fun onWindowFocusChanged(hasFocus: Boolean) {
        super.onWindowFocusChanged(hasFocus)
        if (hasFocus) {
            enableImmersiveFullscreen()
        }
    }

    override fun onDestroy() {
        ioExecutor.shutdownNow()
        super.onDestroy()
    }

    private fun appSaveDir(): File {
        return File(filesDir, "saves").apply { mkdirs() }
    }

    private fun appDiscStageDir(): File {
        return File(filesDir, "discs").apply { mkdirs() }
    }

    private fun enableImmersiveFullscreen() {
        WindowCompat.setDecorFitsSystemWindows(window, false)
        val controller = WindowInsetsControllerCompat(window, window.decorView)
        controller.hide(WindowInsetsCompat.Type.systemBars())
        controller.systemBarsBehavior =
            WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
    }

    private fun showDiscPickerDialog() {
        runOnUiThread {
            AlertDialog.Builder(this)
                .setTitle(R.string.picker_title)
                .setItems(
                    arrayOf(
                        getString(R.string.picker_open_iso),
                        getString(R.string.picker_open_folder),
                        getString(R.string.picker_open_disc2),
                    )
                ) { _, which ->
                    when (which) {
                        0 -> pickDisc1Iso.launch(arrayOf("application/octet-stream", "*/*"))
                        1 -> pickUmdFolder.launch(null)
                        2 -> pickDisc2Iso.launch(arrayOf("application/octet-stream", "*/*"))
                    }
                }
                .setCancelable(true)
                .show()
        }
    }

    /**
     * Streams a SAF-selected `.iso` document into app-local storage so `ogw-vfs` can perform
     * zero-copy random-access ISO9660 sector reads without loading the disc into RAM.
     */
    private fun stageIsoAndLaunch(uri: Uri, isDisc2: Boolean) {
        try {
            contentResolver.takePersistableUriPermission(
                uri,
                Intent.FLAG_GRANT_READ_URI_PERMISSION
            )
        } catch (_: SecurityException) {
            // Provider did not grant persistable permission; one-shot copy still succeeds.
        }

        Toast.makeText(
            this,
            if (isDisc2) "Staging Disc 2 ISO..." else "Staging Disc 1 ISO...",
            Toast.LENGTH_SHORT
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
            } catch (e: Exception) {
                runOnUiThread {
                    Toast.makeText(
                        this,
                        "Failed to load UMD folder: ${e.message}",
                        Toast.LENGTH_LONG
                    ).show()
                }
            }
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
