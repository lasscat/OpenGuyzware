package dev.openguyzware.android

import android.app.Activity
import android.graphics.Color
import android.graphics.drawable.GradientDrawable
import android.media.AudioAttributes
import android.media.AudioFormat
import android.media.AudioTrack
import android.media.MediaCodec
import android.media.MediaExtractor
import android.media.MediaFormat
import android.util.Log
import android.util.TypedValue
import android.view.Gravity
import android.view.Surface
import android.view.SurfaceHolder
import android.view.SurfaceView
import android.view.ViewGroup
import android.widget.FrameLayout
import android.widget.TextView
import java.io.BufferedInputStream
import java.io.DataInputStream
import java.io.EOFException
import java.io.File
import java.io.FileInputStream
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.util.concurrent.atomic.AtomicBoolean

/**
 * Native Android `.pmf` cutscene player backed by hardware `MediaCodec` (`video/avc`) rendering
 * onto a `SurfaceView` overlay plus optional `MediaExtractor` + `AudioTrack` audio playback.
 *
 * Consumes the pure-Rust demuxed `OGWV` framed Annex-B H.264 + microsecond PTS container written
 * by `ogw-android::movie::prepare_android_movie` (no `ffmpeg` binary required).
 *
 * Invokes `onFinished(true)` when playback finishes naturally or the user taps to skip, or
 * `onFinished(false)` if hardware decoding is unsupported/fails so Rust renders its clean
 * skippable fallback card.
 */
class PmfMediaCodecPlayer(
    private val activity: Activity,
    private val videoPacketsPath: String,
    private val audioOmaPath: String,
    private val videoWidth: Int,
    private val videoHeight: Int,
    private val volume: Float,
    private val onFinished: (completed: Boolean) -> Unit,
) {
    companion object {
        private const val TAG = "OgwPmfPlayer"
        private const val OGWV_MAGIC = "OGWV"
    }

    private val stopped = AtomicBoolean(false)
    private val finishedNotified = AtomicBoolean(false)

    @Volatile
    private var overlayContainer: FrameLayout? = null

    @Volatile
    private var videoThread: Thread? = null

    @Volatile
    private var audioThread: Thread? = null

    fun start() {
        activity.runOnUiThread {
            if (stopped.get()) {
                notifyFinished(true)
                return@runOnUiThread
            }
            val root = activity.findViewById<ViewGroup>(android.R.id.content)
            if (root == null) {
                notifyFinished(false)
                return@runOnUiThread
            }

            val container = FrameLayout(activity).apply {
                setBackgroundColor(Color.BLACK)
                isClickable = true
                isFocusable = true
                setOnClickListener {
                    stop(completed = true)
                }
            }

            val surfaceView = SurfaceView(activity).apply {
                // Render above GameActivity's Vulkan/GLES SurfaceView cleanly
                setZOrderMediaOverlay(true)
            }

            val fitLp = computeAspectFitParams(root.width, root.height, videoWidth, videoHeight)
            container.addView(surfaceView, fitLp)

            val skipPill = TextView(activity).apply {
                text = activity.getString(R.string.movie_tap_to_skip)
                setTextColor(Color.WHITE)
                setTextSize(TypedValue.COMPLEX_UNIT_SP, 13f)
                val padH = dpToPx(14)
                val padV = dpToPx(7)
                setPadding(padH, padV, padH, padV)
                background = GradientDrawable().apply {
                    setColor(Color.argb(170, 20, 24, 34))
                    cornerRadius = dpToPx(16).toFloat()
                    setStroke(dpToPx(1), Color.argb(130, 140, 185, 255))
                }
            }
            val pillLp = FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT,
                ViewGroup.LayoutParams.WRAP_CONTENT,
                Gravity.TOP or Gravity.END,
            ).apply {
                topMargin = dpToPx(16)
                marginEnd = dpToPx(20)
            }
            container.addView(skipPill, pillLp)

            surfaceView.holder.addCallback(object : SurfaceHolder.Callback {
                override fun surfaceCreated(holder: SurfaceHolder) {
                    if (stopped.get()) return
                    launchPlaybackThreads(holder.surface)
                }

                override fun surfaceChanged(
                    holder: SurfaceHolder,
                    format: Int,
                    width: Int,
                    height: Int,
                ) = Unit

                override fun surfaceDestroyed(holder: SurfaceHolder) {
                    stop(completed = true)
                }
            })

            overlayContainer = container
            root.addView(
                container,
                ViewGroup.LayoutParams(
                    ViewGroup.LayoutParams.MATCH_PARENT,
                    ViewGroup.LayoutParams.MATCH_PARENT,
                ),
            )
            container.post {
                if (container.width > 0 && container.height > 0) {
                    surfaceView.layoutParams = computeAspectFitParams(
                        container.width,
                        container.height,
                        videoWidth,
                        videoHeight,
                    )
                }
            }
        }
    }

    fun stop(completed: Boolean = true) {
        if (!stopped.compareAndSet(false, true)) {
            return
        }
        videoThread?.interrupt()
        audioThread?.interrupt()
        removeOverlayAndFinish(completed)
    }

    private fun launchPlaybackThreads(surface: Surface) {
        if (audioOmaPath.isNotEmpty() && File(audioOmaPath).isFile) {
            audioThread = Thread({ runAudioPlayback(audioOmaPath, volume) }, "ogw-pmf-audio").apply {
                isDaemon = true
                start()
            }
        }

        videoThread = Thread({
            val ok = runVideoPlayback(videoPacketsPath, surface)
            stopped.set(true)
            audioThread?.interrupt()
            removeOverlayAndFinish(ok)
        }, "ogw-pmf-video").apply {
            isDaemon = true
            start()
        }
    }

    private fun runVideoPlayback(path: String, surface: Surface): Boolean {
        val file = File(path)
        if (!file.isFile) {
            Log.w(TAG, "OGWV video stream missing: $path")
            return false
        }

        var codec: MediaCodec? = null
        try {
            DataInputStream(BufferedInputStream(FileInputStream(file), 128 * 1024)).use { input ->
                val header = ByteArray(24)
                input.readFully(header)
                val magic = String(header, 0, 4, Charsets.US_ASCII)
                if (magic != OGWV_MAGIC) {
                    Log.w(TAG, "Invalid OGWV header magic: $magic")
                    return false
                }
                val hdrBuf = ByteBuffer.wrap(header).order(ByteOrder.LITTLE_ENDIAN)
                hdrBuf.position(4)
                val width = (hdrBuf.short.toInt() and 0xFFFF).coerceAtLeast(16)
                val height = (hdrBuf.short.toInt() and 0xFFFF).coerceAtLeast(16)

                val format = MediaFormat.createVideoFormat(MediaFormat.MIMETYPE_VIDEO_AVC, width, height)
                codec = MediaCodec.createDecoderByType(MediaFormat.MIMETYPE_VIDEO_AVC).apply {
                    configure(format, surface, null, 0)
                    start()
                }
                val decoder = codec!!
                val bufferInfo = MediaCodec.BufferInfo()
                val pktHdr = ByteArray(12)
                var inputDone = false
                var outputDone = false
                var firstPtsUs = -1L
                var playbackStartNs = 0L

                while (!stopped.get() && !outputDone) {
                    if (!inputDone) {
                        val pkt = readNextOgwvPacket(input, pktHdr)
                        if (pkt == null) {
                            queueEndOfStream(decoder)
                            inputDone = true
                        } else {
                            if (!feedPacketToDecoder(decoder, pkt.first, pkt.second)) {
                                break
                            }
                        }
                    }

                    // Drain any decoded frames ready for rendering onto the SurfaceView
                    while (!stopped.get()) {
                        val outIdx = decoder.dequeueOutputBuffer(bufferInfo, if (inputDone) 10_000L else 0L)
                        when {
                            outIdx >= 0 -> {
                                val isEos = (bufferInfo.flags and MediaCodec.BUFFER_FLAG_END_OF_STREAM) != 0
                                val render = bufferInfo.size > 0 && !stopped.get()
                                if (render) {
                                    if (firstPtsUs < 0L) {
                                        firstPtsUs = bufferInfo.presentationTimeUs
                                        playbackStartNs = System.nanoTime()
                                    } else {
                                        val targetUs = (bufferInfo.presentationTimeUs - firstPtsUs).coerceAtLeast(0L)
                                        paceUntil(playbackStartNs, targetUs)
                                    }
                                }
                                decoder.releaseOutputBuffer(outIdx, render)
                                if (isEos) {
                                    outputDone = true
                                    break
                                }
                            }
                            outIdx == MediaCodec.INFO_TRY_AGAIN_LATER -> break
                            outIdx == MediaCodec.INFO_OUTPUT_FORMAT_CHANGED -> Unit
                            else -> break
                        }
                    }
                }
                return true
            }
        } catch (t: Throwable) {
            if (!stopped.get()) {
                Log.w(TAG, "Hardware MediaCodec playback unavailable; falling back to card: ${t.message}")
                return false
            }
            return true
        } finally {
            try {
                codec?.stop()
            } catch (_: Throwable) {
            }
            try {
                codec?.release()
            } catch (_: Throwable) {
            }
        }
    }

    private fun readNextOgwvPacket(input: DataInputStream, pktHdr: ByteArray): Pair<Long, ByteArray>? {
        return try {
            input.readFully(pktHdr)
            val bb = ByteBuffer.wrap(pktHdr).order(ByteOrder.LITTLE_ENDIAN)
            val ptsUs = bb.long
            val len = bb.int
            if (len <= 0 || len > 16 * 1024 * 1024) {
                return null
            }
            val payload = ByteArray(len)
            input.readFully(payload)
            ptsUs to payload
        } catch (_: EOFException) {
            null
        }
    }

    private fun feedPacketToDecoder(decoder: MediaCodec, ptsUs: Long, payload: ByteArray): Boolean {
        var offset = 0
        while (offset < payload.size && !stopped.get()) {
            val inIdx = decoder.dequeueInputBuffer(10_000L)
            if (inIdx < 0) continue
            val inBuf = decoder.getInputBuffer(inIdx) ?: continue
            inBuf.clear()
            val chunk = minOf(payload.size - offset, inBuf.remaining())
            inBuf.put(payload, offset, chunk)
            decoder.queueInputBuffer(inIdx, 0, chunk, ptsUs, 0)
            offset += chunk
        }
        return !stopped.get()
    }

    private fun queueEndOfStream(decoder: MediaCodec) {
        while (!stopped.get()) {
            val inIdx = decoder.dequeueInputBuffer(10_000L)
            if (inIdx >= 0) {
                decoder.queueInputBuffer(inIdx, 0, 0, 0L, MediaCodec.BUFFER_FLAG_END_OF_STREAM)
                return
            }
        }
    }

    private fun paceUntil(startNs: Long, targetElapsedUs: Long) {
        while (!stopped.get()) {
            val elapsedUs = (System.nanoTime() - startNs) / 1_000L
            val remainingMs = (targetElapsedUs - elapsedUs) / 1_000L
            if (remainingMs <= 2L) return
            try {
                Thread.sleep(minOf(remainingMs, 15L))
            } catch (_: InterruptedException) {
                return
            }
        }
    }

    /**
     * Best-effort audio playback for the demuxed Sony OpenMG `EA3` (`.oma`) stream using Android's
     * `MediaExtractor` + `MediaCodec` -> `AudioTrack`. If the device lacks an ATRAC3plus decoder,
     * this exits silently while video playback continues smoothly.
     */
    private fun runAudioPlayback(omaPath: String, gain: Float) {
        var extractor: MediaExtractor? = null
        var decoder: MediaCodec? = null
        var audioTrack: AudioTrack? = null
        try {
            extractor = MediaExtractor().apply { setDataSource(omaPath) }
            var trackIndex = -1
            var trackFormat: MediaFormat? = null
            for (i in 0 until extractor.trackCount) {
                val fmt = extractor.getTrackFormat(i)
                val mime = fmt.getString(MediaFormat.KEY_MIME) ?: continue
                if (mime.startsWith("audio/")) {
                    trackIndex = i
                    trackFormat = fmt
                    break
                }
            }
            if (trackIndex < 0 || trackFormat == null) return
            val mime = trackFormat.getString(MediaFormat.KEY_MIME) ?: return
            extractor.selectTrack(trackIndex)

            val sampleRate = if (trackFormat.containsKey(MediaFormat.KEY_SAMPLE_RATE)) {
                trackFormat.getInteger(MediaFormat.KEY_SAMPLE_RATE)
            } else {
                44_100
            }
            val channels = if (trackFormat.containsKey(MediaFormat.KEY_CHANNEL_COUNT)) {
                trackFormat.getInteger(MediaFormat.KEY_CHANNEL_COUNT)
            } else {
                2
            }
            val channelMask = if (channels <= 1) {
                AudioFormat.CHANNEL_OUT_MONO
            } else {
                AudioFormat.CHANNEL_OUT_STEREO
            }
            val minBuf = AudioTrack.getMinBufferSize(
                sampleRate,
                channelMask,
                AudioFormat.ENCODING_PCM_16BIT,
            ).coerceAtLeast(8192)

            audioTrack = AudioTrack.Builder()
                .setAudioAttributes(
                    AudioAttributes.Builder()
                        .setUsage(AudioAttributes.USAGE_GAME)
                        .setContentType(AudioAttributes.CONTENT_TYPE_MOVIE)
                        .build(),
                )
                .setAudioFormat(
                    AudioFormat.Builder()
                        .setSampleRate(sampleRate)
                        .setEncoding(AudioFormat.ENCODING_PCM_16BIT)
                        .setChannelMask(channelMask)
                        .build(),
                )
                .setBufferSizeInBytes(minBuf * 2)
                .setTransferMode(AudioTrack.MODE_STREAM)
                .build()
                .apply {
                    setVolume(gain.coerceIn(0f, 1f))
                    play()
                }

            decoder = MediaCodec.createDecoderByType(mime).apply {
                configure(trackFormat, null, null, 0)
                start()
            }

            val info = MediaCodec.BufferInfo()
            var eos = false
            while (!stopped.get()) {
                if (!eos) {
                    val inIdx = decoder.dequeueInputBuffer(5_000L)
                    if (inIdx >= 0) {
                        val inBuf = decoder.getInputBuffer(inIdx)
                        if (inBuf != null) {
                            val read = extractor.readSampleData(inBuf, 0)
                            if (read < 0) {
                                decoder.queueInputBuffer(
                                    inIdx,
                                    0,
                                    0,
                                    0L,
                                    MediaCodec.BUFFER_FLAG_END_OF_STREAM,
                                )
                                eos = true
                            } else {
                                decoder.queueInputBuffer(inIdx, 0, read, extractor.sampleTime, 0)
                                extractor.advance()
                            }
                        }
                    }
                }

                val outIdx = decoder.dequeueOutputBuffer(info, 5_000L)
                if (outIdx >= 0) {
                    val outBuf = decoder.getOutputBuffer(outIdx)
                    if (outBuf != null && info.size > 0 && !stopped.get()) {
                        outBuf.position(info.offset)
                        outBuf.limit(info.offset + info.size)
                        audioTrack.write(outBuf, info.size, AudioTrack.WRITE_BLOCKING)
                    }
                    decoder.releaseOutputBuffer(outIdx, false)
                    if ((info.flags and MediaCodec.BUFFER_FLAG_END_OF_STREAM) != 0) {
                        break
                    }
                }
            }
        } catch (_: Throwable) {
            // Optional audio track unavailable on this Android build; video continues cleanly.
        } finally {
            try {
                audioTrack?.stop()
            } catch (_: Throwable) {
            }
            try {
                audioTrack?.release()
            } catch (_: Throwable) {
            }
            try {
                decoder?.stop()
            } catch (_: Throwable) {
            }
            try {
                decoder?.release()
            } catch (_: Throwable) {
            }
            try {
                extractor?.release()
            } catch (_: Throwable) {
            }
        }
    }

    private fun removeOverlayAndFinish(completed: Boolean) {
        activity.runOnUiThread {
            overlayContainer?.let { container ->
                (container.parent as? ViewGroup)?.removeView(container)
            }
            overlayContainer = null
            notifyFinished(completed)
        }
    }

    private fun notifyFinished(completed: Boolean) {
        if (finishedNotified.compareAndSet(false, true)) {
            onFinished(completed)
        }
    }

    private fun computeAspectFitParams(
        containerW: Int,
        containerH: Int,
        vidW: Int,
        vidH: Int,
    ): FrameLayout.LayoutParams {
        if (containerW <= 0 || containerH <= 0 || vidW <= 0 || vidH <= 0) {
            return FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.MATCH_PARENT,
                Gravity.CENTER,
            )
        }
        val aspect = vidW.toFloat() / vidH.toFloat()
        val containerAspect = containerW.toFloat() / containerH.toFloat()
        val (fitW, fitH) = if (containerAspect >= aspect) {
            (containerH * aspect).toInt().coerceAtLeast(1) to containerH
        } else {
            containerW to (containerW / aspect).toInt().coerceAtLeast(1)
        }
        return FrameLayout.LayoutParams(fitW, fitH, Gravity.CENTER)
    }

    private fun dpToPx(dp: Int): Int {
        return TypedValue.applyDimension(
            TypedValue.COMPLEX_UNIT_DIP,
            dp.toFloat(),
            activity.resources.displayMetrics,
        ).toInt()
    }
}
