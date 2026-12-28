package eu.liteaura.phone

import android.annotation.SuppressLint
import android.content.Context
import android.graphics.ImageFormat
import android.graphics.Matrix
import android.graphics.RectF
import android.graphics.SurfaceTexture
import android.hardware.camera2.CameraCaptureSession
import android.hardware.camera2.CameraCharacteristics
import android.hardware.camera2.CameraDevice
import android.hardware.camera2.CameraManager
import android.hardware.camera2.CaptureRequest
import android.media.ImageReader
import android.os.Handler
import android.os.HandlerThread
import android.view.Surface
import android.view.TextureView

/** The camera's picture, read for a code until one is found. Needs the camera's permission. */
@SuppressLint("ViewConstructor", "MissingPermission")
class Scanner(context: Context, private val found: (String?) -> Unit) : TextureView(context), TextureView.SurfaceTextureListener {
    private val thread = HandlerThread("scanner").apply { start() }
    private val work = Handler(thread.looper)
    private var camera: CameraDevice? = null
    private var reader: ImageReader? = null
    private var done = false
    private val w = 1280
    private val h = 720

    init { surfaceTextureListener = this }

    private fun tell(text: String?) = post {
        if (!done) {
            done = true
            found(text)
        }
    }

    override fun onSurfaceTextureAvailable(s: SurfaceTexture, vw: Int, vh: Int) {
        turn(vw, vh)
        s.setDefaultBufferSize(w, h)
        val m = context.getSystemService(CameraManager::class.java)
        runCatching {
            val facing = { id: String -> m.getCameraCharacteristics(id).get(CameraCharacteristics.LENS_FACING) }
            val id = m.cameraIdList.firstOrNull { facing(it) == CameraCharacteristics.LENS_FACING_BACK } ?: m.cameraIdList.first()
            m.openCamera(id, object : CameraDevice.StateCallback() {
                override fun onOpened(c: CameraDevice) {
                    camera = c
                    runCatching { look(c, Surface(s)) }.onFailure { tell(null) }
                }
                override fun onDisconnected(c: CameraDevice) { c.close(); tell(null) }
                override fun onError(c: CameraDevice, e: Int) { c.close(); tell(null) }
            }, work)
        }.onFailure { tell(null) }
    }

    private fun look(c: CameraDevice, screen: Surface) {
        val r = ImageReader.newInstance(w, h, ImageFormat.YUV_420_888, 2)
        reader = r
        r.setOnImageAvailableListener({
            val i = it.acquireLatestImage() ?: return@setOnImageAvailableListener
            val text = i.use {
                val p = i.planes[0]
                val b = ByteArray(p.buffer.remaining())
                p.buffer.get(b)
                Native.scan(b, i.width, i.height, p.rowStride)
            }
            if (text != null) tell(text)
        }, work)
        val request = c.createCaptureRequest(CameraDevice.TEMPLATE_PREVIEW).apply {
            addTarget(screen)
            addTarget(r.surface)
            set(CaptureRequest.CONTROL_AF_MODE, CaptureRequest.CONTROL_AF_MODE_CONTINUOUS_PICTURE)
        }
        @Suppress("DEPRECATION") // Its successor needs Android 9.
        c.createCaptureSession(listOf(screen, r.surface), object : CameraCaptureSession.StateCallback() {
            override fun onConfigured(s: CameraCaptureSession) { runCatching { s.setRepeatingRequest(request.build(), null, work) }.onFailure { tell(null) } }
            override fun onConfigureFailed(s: CameraCaptureSession) { tell(null) }
        }, work)
    }

    /** The picture upright and filling the view, however the device is held. */
    private fun turn(vw: Int, vh: Int) {
        val turned = display?.rotation ?: Surface.ROTATION_0
        val m = Matrix()
        val view = RectF(0f, 0f, vw.toFloat(), vh.toFloat())
        val (cx, cy) = view.centerX() to view.centerY()
        if (turned == Surface.ROTATION_90 || turned == Surface.ROTATION_270) {
            val pic = RectF(0f, 0f, h.toFloat(), w.toFloat())
            pic.offset(cx - pic.centerX(), cy - pic.centerY())
            m.setRectToRect(view, pic, Matrix.ScaleToFit.FILL)
            val scale = maxOf(vh.toFloat() / h, vw.toFloat() / w)
            m.postScale(scale, scale, cx, cy)
            m.postRotate(90f * (turned - 2), cx, cy)
        } else {
            val scale = maxOf(vw.toFloat() / h, vh.toFloat() / w)
            m.setScale(h * scale / vw, w * scale / vh, cx, cy)
            if (turned == Surface.ROTATION_180) m.postRotate(180f, cx, cy)
        }
        setTransform(m)
    }

    override fun onSurfaceTextureSizeChanged(s: SurfaceTexture, vw: Int, vh: Int) = turn(vw, vh)
    override fun onSurfaceTextureUpdated(s: SurfaceTexture) {}
    override fun onSurfaceTextureDestroyed(s: SurfaceTexture): Boolean {
        done = true
        work.post {
            camera?.close()
            reader?.close()
            thread.quitSafely()
        }
        return true
    }
}
