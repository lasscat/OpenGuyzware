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
import android.view.GestureDetector
import android.view.Gravity
import android.view.MotionEvent
import android.view.Surface
import android.view.SurfaceHolder
import android.view.SurfaceView
import android.view.ViewGroup
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.TextView
import java.io.BufferedInputStream
import java.io.DataInputStream
import java.io.EOFException
import java.io.File
import java.io.FileInputStream
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicLong

/**
 * Native Android `.pmf` / `.usm` cutscene player backed by hardware `MediaCodec` rendering onto
 * a `SurfaceView` overlay plus synchronized `AudioTrack` audio playback (either staged PCM16
 * `.wav` decoded from CRI ADX/HCA in Rust, or optional `MediaExtractor` + `MediaCodec` for Sony
 * OpenMG `EA3` `.oma`).
 *
 * Consumes the pure-Rust demuxed `OGWV` framed elementary stream + microsecond PTS container
 * written by `ogw-android::movie` (no `ffmpeg` binary required). Header bytes `[22..24]` select
 * the video codec (`0 = H.264`, `1 = MPEG-2`, `2 = MPEG-1`, `3 = VP9`).
 *
 * Invokes `onFinished(true)` when playback finishes naturally or the user skips, or
 * `onFinished(false)` if hardware decoding is unsupported/fails so Rust renders its clean
 * skippable fallback card.
 */
class PmfMediaCodecPlayer(
    private val activity: Activity,
    private val videoPacketsPath: String,
    private val audioPath: String,
    private val videoWidth: Int,
    private val videoHeight: Int,
    private val volume: Float,
    private val onFinished: (completed: Boolean) -> Unit,
) {
    companion object {
        private const val TAG = "OgwPmfPlayer"
        private const val OGWV_MAGIC = "OGWV"
        private const val OGWV_CODEC_H264 = 0
        private const val OGWV_CODEC_MPEG2 = 1
        private const val OGWV_CODEC_MPEG1 = 2
        private const val OGWV_CODEC_VP9 = 3
        private const val MIME_VIDEO_MPEG = "video/mpeg"

        private fun candidateMimeTypes(codecId: Int): List<String>? = when (codecId) {
            OGWV_CODEC_H264 -> listOf(MediaFormat.MIMETYPE_VIDEO_AVC)
            OGWV_CODEC_MPEG2 -> listOf(MediaFormat.MIMETYPE_VIDEO_MPEG2)
            // Android's MPEG-2 MediaCodec typically handles MPEG-1 elementary streams too.
            OGWV_CODEC_MPEG1 -> listOf(MediaFormat.MIMETYPE_VIDEO_MPEG2, MIME_VIDEO_MPEG)
            OGWV_CODEC_VP9 -> listOf(MediaFormat.MIMETYPE_VIDEO_VP9)
            else -> null
        }
    }

    private val stopped = AtomicBoolean(false)
    private val paused = AtomicBoolean(false)
    private val finishedNotified = AtomicBoolean(false)
    private val pauseLock = Object()
    private val totalPausedNs = AtomicLong(0L)

    @Volatile
    private var pauseStartedNs: Long = 0L

    @Volatile
    private var videoClockStarted: Boolean = false

    @Volatile
    private var activeAudioTrack: AudioTrack? = null

    @Volatile
    private var overlayContainer: FrameLayout? = null

    @Volatile
    private var pauseButton: TextView? = null

    @Volatile
    private var videoThread: Thread? = null

    @Volatile
    private var audioThread: Thread? = null

    fun isPaused(): Boolean = paused.get()

    fun pause() {
        if (stopped.get() || !paused.compareAndSet(false, true)) {
            return
        }
        pauseStartedNs = System.nanoTime()
        activeAudioTrack?.let { track ->
            try {
                if (track.state == AudioTrack.STATE_INITIALIZED) {
                    track.pause()
                }
            } catch (_: IllegalStateException) {
            }
        }
        activity.runOnUiThread {
            pauseButton?.text = activity.getString(R.string.movie_resume)
        }
    }

    fun resume() {
        if (stopped.get() || !paused.compareAndSet(true, false)) {
            return
        }
        val started = pauseStartedNs
        if (started > 0L) {
            val delta = (System.nanoTime() - started).coerceAtLeast(0L)
            totalPausedNs.addAndGet(delta)
            pauseStartedNs = 0L
        }
        activeAudioTrack?.let { track ->
            try {
                if (!stopped.get() && track.state == AudioTrack.STATE_INITIALIZED) {
                    track.play()
                }
            } catch (_: IllegalStateException) {
            }
        }
        synchronized(pauseLock) {
            pauseLock.notifyAll()
        }
        activity.runOnUiThread {
            pauseButton?.text = activity.getString(R.string.movie_pause)
        }
    }

    fun togglePause() {
        if (paused.get()) {
            resume()
        } else {
            pause()
        }
    }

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

            val doubleTapDetector = GestureDetector(
                activity,
                object : GestureDetector.SimpleOnGestureListener() {
                    override fun onDoubleTap(e: MotionEvent): Boolean {
                        stop(completed = true)
                        return true
                    }
                },
            )

            val container = FrameLayout(activity).apply {
                setBackgroundColor(Color.BLACK)
                isClickable = true
                isFocusable = true
                setOnTouchListener { _, event ->
                    doubleTapDetector.onTouchEvent(event)
                    true
                }
            }

            val surfaceView = SurfaceView(activity).apply {
                // Render above GameActivity's Vulkan/GLES SurfaceView cleanly.
                setZOrderMediaOverlay(true)
            }

            val fitLp = computeAspectFitParams(root.width, root.height, videoWidth, videoHeight)
            container.addView(surfaceView, fitLp)

            val controlsBar = LinearLayout(activity).apply {
                orientation = LinearLayout.HORIZONTAL
                gravity = Gravity.CENTER_VERTICAL
            }

            val pausePill = createControlPill(activity.getString(R.string.movie_pause)).apply {
                setOnClickListener {
                    togglePause()
                }
            }
            pauseButton = pausePill

            val skipPill = createControlPill(activity.getString(R.string.movie_skip)).apply {
                setOnClickListener {
                    stop(completed = true)
                }
            }

            controlsBar.addView(
                pausePill,
                LinearLayout.LayoutParams(
                    ViewGroup.LayoutParams.WRAP_CONTENT,
                    ViewGroup.LayoutParams.WRAP_CONTENT,
                ).apply {
                    marginEnd = dpToPx(8)
                },
            )
            controlsBar.addView(
                skipPill,
                LinearLayout.LayoutParams(
                    ViewGroup.LayoutParams.WRAP_CONTENT,
                    ViewGroup.LayoutParams.WRAP_CONTENT,
                ),
            )

            val barLp = FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT,
                ViewGroup.LayoutParams.WRAP_CONTENT,
                Gravity.TOP or Gravity.END,
            ).apply {
                topMargin = dpToPx(16)
                marginEnd = dpToPx(20)
            }
            container.addView(controlsBar, barLp)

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
        paused.set(false)
        synchronized(pauseLock) {
            pauseLock.notifyAll()
        }
        videoThread?.interrupt()
        audioThread?.interrupt()
        removeOverlayAndFinish(completed)
    }

    private fun createControlPill(label: String): TextView {
        return TextView(activity).apply {
            text = label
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
            isClickable = true
            isFocusable = true
        }
    }

    private fun launchPlaybackThreads(surface: Surface) {
        if (audioPath.isNotEmpty() && File(audioPath).isFile) {
            val isWav = audioPath.endsWith(".wav", ignoreCase = true)
            audioThread = Thread(
                {
                    if (isWav) {
                        runWavAudioPlayback(audioPath, volume)
                    } else {
                        runOmaAudioPlayback(audioPath, volume)
                    }
                },
                "ogw-pmf-audio",
            ).apply {
                isDaemon = true
                start()
            }
        }

        videoThread = Thread({
            val ok = runVideoPlayback(videoPacketsPath, surface)
            stopped.set(true)
            paused.set(false)
            synchronized(pauseLock) {
                pauseLock.notifyAll()
            }
            audioThread?.interrupt()
            removeOverlayAndFinish(ok)
        }, "ogw-pmf-video").apply {
            isDaemon = true
            start()
        }
    }

    private fun createConfiguredDecoder(
        codecId: Int,
        width: Int,
        height: Int,
        surface: Surface,
    ): MediaCodec? {
        val mimes = candidateMimeTypes(codecId)
        if (mimes.isNullOrEmpty()) {
            Log.w(TAG, "Unsupported OGWV codec_id: $codecId")
            return null
        }
        for (mime in mimes) {
            var candidate: MediaCodec? = null
            try {
                val format = MediaFormat.createVideoFormat(mime, width, height)
                candidate = MediaCodec.createDecoderByType(mime).apply {
                    configure(format, surface, null, 0)
                    start()
                }
                return candidate
            } catch (t: Throwable) {
                Log.w(TAG, "Failed to initialize MediaCodec for $mime: ${t.message}")
                try {
                    candidate?.release()
                } catch (_: Throwable) {
                }
            }
        }
        return null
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
                hdrBuf.position(22)
                val codecId = hdrBuf.short.toInt() and 0xFFFF

                codec = createConfiguredDecoder(codecId, width, height, surface)
                val decoder = codec ?: return false

                val bufferInfo = MediaCodec.BufferInfo()
                val pktHdr = ByteArray(12)
                var inputDone = false
                var outputDone = false
                var firstPtsUs = -1L
                var playbackStartNs = 0L

                while (!stopped.get() && !outputDone) {
                    awaitIfPaused()
                    if (stopped.get()) break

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

                    // Drain any decoded frames ready for rendering onto the SurfaceView.
                    while (!stopped.get()) {
                        awaitIfPaused()
                        if (stopped.get()) break

                        val outIdx = decoder.dequeueOutputBuffer(bufferInfo, if (inputDone) 10_000L else 0L)
                        when {
                            outIdx >= 0 -> {
                                val isEos = (bufferInfo.flags and MediaCodec.BUFFER_FLAG_END_OF_STREAM) != 0
                                val render = bufferInfo.size > 0 && !stopped.get()
                                if (render) {
                                    if (firstPtsUs < 0L) {
                                        firstPtsUs = bufferInfo.presentationTimeUs
                                        playbackStartNs = System.nanoTime()
                                        videoClockStarted = true
                                        synchronized(pauseLock) {
                                            pauseLock.notifyAll()
                                        }
                                    } else {
                                        val targetUs = (bufferInfo.presentationTimeUs - firstPtsUs).coerceAtLeast(0L)
                                        paceUntil(playbackStartNs, targetUs)
                                    }
                                }
                                decoder.releaseOutputBuffer(outIdx, render && !stopped.get())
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
            videoClockStarted = true
            synchronized(pauseLock) {
                pauseLock.notifyAll()
            }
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
            awaitIfPaused()
            if (stopped.get()) return false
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

    private fun awaitIfPaused() {
        if (!paused.get()) return
        synchronized(pauseLock) {
            while (paused.get() && !stopped.get()) {
                try {
                    pauseLock.wait(50L)
                } catch (_: InterruptedException) {
                    return
                }
            }
        }
    }

    private fun paceUntil(startNs: Long, targetElapsedUs: Long) {
        while (!stopped.get()) {
            awaitIfPaused()
            if (stopped.get()) return
            val elapsedUs = (System.nanoTime() - startNs - totalPausedNs.get()) / 1_000L
            val remainingMs = (targetElapsedUs - elapsedUs) / 1_000L
            if (remainingMs <= 2L) return
            synchronized(pauseLock) {
                if (paused.get() || stopped.get()) return@synchronized
                try {
                    pauseLock.wait(minOf(remainingMs, 15L))
                } catch (_: InterruptedException) {
                    return
                }
            }
        }
    }

    /**
     * Streams a staged RIFF `WAVE` PCM16 file (decoded in pure Rust from CRI ADX/HCA) directly
     * into Android's `AudioTrack`, synchronized with the video clock and pause/resume controls.
     */
    private fun runWavAudioPlayback(wavPath: String, gain: Float) {
        var audioTrack: AudioTrack? = null
        try {
            BufferedInputStream(FileInputStream(wavPath), 64 * 1024).use { raw ->
                val input = DataInputStream(raw)
                val riffHdr = ByteArray(12)
                input.readFully(riffHdr)
                val riffMagic = String(riffHdr, 0, 4, Charsets.US_ASCII)
                val waveMagic = String(riffHdr, 8, 4, Charsets.US_ASCII)
                if (riffMagic != "RIFF" || waveMagic != "WAVE") {
                    Log.w(TAG, "Invalid WAV header in $wavPath")
                    return
                }

                var foundFmt = false
                var audioFormat = 0
                var channels = 0
                var sampleRate = 0
                var bitsPerSample = 0
                var dataRemaining = -1L
                val chunkHdr = ByteArray(8)

                while (true) {
                    val read = try {
                        input.readFully(chunkHdr)
                        true
                    } catch (_: EOFException) {
                        false
                    }
                    if (!read) break

                    val chunkId = String(chunkHdr, 0, 4, Charsets.US_ASCII)
                    val chunkSize = ByteBuffer.wrap(chunkHdr, 4, 4)
                        .order(ByteOrder.LITTLE_ENDIAN)
                        .int
                        .toLong() and 0xFFFF_FFFFL

                    if (chunkId == "fmt " && chunkSize >= 16L) {
                        val fmtBuf = ByteArray(16)
                        input.readFully(fmtBuf)
                        val bb = ByteBuffer.wrap(fmtBuf).order(ByteOrder.LITTLE_ENDIAN)
                        audioFormat = bb.short.toInt() and 0xFFFF
                        channels = bb.short.toInt() and 0xFFFF
                        sampleRate = bb.int
                        bb.position(14)
                        bitsPerSample = bb.short.toInt() and 0xFFFF
                        val extra = chunkSize - 16L + (chunkSize and 1L)
                        if (extra > 0L) skipFully(input, extra)
                        foundFmt = true
                    } else if (chunkId == "data") {
                        dataRemaining = chunkSize
                        break
                    } else {
                        skipFully(input, chunkSize + (chunkSize and 1L))
                    }
                }

                if (!foundFmt || audioFormat != 1 || bitsPerSample != 16 || channels !in 1..2 || sampleRate <= 0 || dataRemaining <= 0L) {
                    Log.w(TAG, "Unsupported WAV PCM16 format in $wavPath")
                    return
                }

                // Wait briefly for the first video frame so A/V start in lockstep.
                val waitDeadlineNs = System.nanoTime() + 1_000_000_000L
                synchronized(pauseLock) {
                    while (!videoClockStarted && !stopped.get() && System.nanoTime() < waitDeadlineNs) {
                        try {
                            pauseLock.wait(20L)
                        } catch (_: InterruptedException) {
                            return
                        }
                    }
                }
                awaitIfPaused()
                if (stopped.get()) return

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
                        if (!paused.get()) {
                            play()
                        }
                    }
                activeAudioTrack = audioTrack

                val frameBytes = channels * 2
                val pcmBuf = ByteArray((8192 / frameBytes) * frameBytes)
                var remaining = dataRemaining
                while (remaining > 0L && !stopped.get()) {
                    awaitIfPaused()
                    if (stopped.get()) break
                    val toRead = minOf(pcmBuf.size.toLong(), remaining).toInt()
                    val n = input.read(pcmBuf, 0, toRead)
                    if (n <= 0) break
                    var offset = 0
                    while (offset < n && !stopped.get()) {
                        awaitIfPaused()
                        if (stopped.get()) break
                        val written = audioTrack.write(pcmBuf, offset, n - offset, AudioTrack.WRITE_BLOCKING)
                        if (written <= 0) break
                        offset += written
                    }
                    remaining -= n.toLong()
                }
            }
        } catch (t: Throwable) {
            if (!stopped.get()) {
                Log.w(TAG, "WAV audio playback failed cleanly: ${t.message}")
            }
        } finally {
            activeAudioTrack = null
            try {
                audioTrack?.stop()
            } catch (_: Throwable) {
            }
            try {
                audioTrack?.release()
            } catch (_: Throwable) {
            }
        }
    }

    private fun skipFully(input: DataInputStream, bytes: Long) {
        var left = bytes
        while (left > 0L) {
            val skipped = input.skip(left)
            if (skipped > 0L) {
                left -= skipped
            } else {
                if (input.read() < 0) return
                left -= 1L
            }
        }
    }

    /**
     * Best-effort audio playback for the demuxed Sony OpenMG `EA3` (`.oma`) stream using Android's
     * `MediaExtractor` + `MediaCodec` -> `AudioTrack`. If the device lacks an ATRAC3plus decoder,
     * this exits silently while video playback continues smoothly.
     */
    private fun runOmaAudioPlayback(omaPath: String, gain: Float) {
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
                    if (!paused.get()) {
                        play()
                    }
                }
            activeAudioTrack = audioTrack

            decoder = MediaCodec.createDecoderByType(mime).apply {
                configure(trackFormat, null, null, 0)
                start()
            }

            val info = MediaCodec.BufferInfo()
            var eos = false
            while (!stopped.get()) {
                awaitIfPaused()
                if (stopped.get()) break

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
            activeAudioTrack = null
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
            pauseButton = null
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
