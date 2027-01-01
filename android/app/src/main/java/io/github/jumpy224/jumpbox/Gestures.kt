package io.github.jumpy224.jumpbox

import android.annotation.SuppressLint
import android.content.Context
import android.content.res.ColorStateList
import android.view.Gravity
import android.view.HapticFeedbackConstants
import android.view.MotionEvent
import android.view.VelocityTracker
import android.view.View
import android.view.ViewConfiguration
import android.webkit.WebView
import android.widget.FrameLayout
import android.widget.LinearLayout
import kotlin.math.abs

/** A row that can be dragged sideways. Taps still go to whatever is on it. */
@SuppressLint("ViewConstructor")
class SwipeRow(c: Context) : LinearLayout(c) {
    var canDrag: () -> Boolean = { false }
    var onDrag: (Float) -> Unit = {}
    /** How far, and how fast in pixels a second. Both 0 when Android took the gesture back. */
    var onDrop: (Float, Float) -> Unit = { _, _ -> }

    private val slop = ViewConfiguration.get(c).scaledTouchSlop
    private var fromX = 0f
    private var fromY = 0f
    private var possible = false
    private var dragging = false
    private var speed: VelocityTracker? = null

    override fun onInterceptTouchEvent(e: MotionEvent): Boolean {
        follow(e)
        return dragging
    }

    @SuppressLint("ClickableViewAccessibility") // what's on the row is clicked, never the row itself
    override fun onTouchEvent(e: MotionEvent): Boolean {
        follow(e)
        return true
    }

    private fun follow(e: MotionEvent) {
        when (e.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                fromX = e.x
                fromY = e.y
                dragging = false
                possible = canDrag()
                speed?.recycle()
                speed = VelocityTracker.obtain()
            }
            MotionEvent.ACTION_MOVE -> {
                val x = e.x - fromX
                if (possible && !dragging && abs(x) > slop && abs(x) > 2 * abs(e.y - fromY)) {
                    dragging = true
                    fromX += if (x > 0) slop else -slop // so it doesn't jump
                }
                if (dragging) onDrag(e.x - fromX)
            }
            MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> {
                if (dragging) {
                    speed?.addMovement(e)
                    speed?.computeCurrentVelocity(1000)
                    if (e.actionMasked == MotionEvent.ACTION_UP) onDrop(e.x - fromX, speed?.xVelocity ?: 0f) else onDrop(0f, 0f)
                }
                dragging = false
                possible = false
                speed?.recycle()
                speed = null
                return
            }
        }
        speed?.addMovement(e)
    }
}

/**
 * A page that says when someone keeps pulling at its top. Only the page knows that: a list inside
 * it, a map or a drawing may want the same movement for itself, and then this stays quiet.
 */
@SuppressLint("ViewConstructor")
class PageView(c: Context, private val pulled: (PageView) -> Unit) : WebView(c) {
    override fun onOverScrolled(x: Int, y: Int, clampedX: Boolean, clampedY: Boolean) {
        super.onOverScrolled(x, y, clampedX, clampedY)
        if (clampedY && y <= 0) pulled(this)
    }
}

/** What's around the page: pull it down past its top to refresh. */
@SuppressLint("ViewConstructor")
class PullDown(c: Context, private val ui: Ui) : FrameLayout(c) {
    /** Is there a page on screen that's at its top? */
    var canPull: () -> Boolean = { false }
    var onRefresh: () -> Unit = {}
    /** Asks the page if this is fine there, at a spot given as parts of its width and height. */
    var mayPull: (Float, Float, (Boolean) -> Unit) -> Unit = { _, _, _ -> }

    private val slop = ViewConfiguration.get(c).scaledTouchSlop
    private val icon = ui.icon(R.drawable.i_reload, ui.p.muted)
    private val badge = FrameLayout(c).apply {
        background = ui.round(ui.p.surface, 20)
        elevation = ui.dp(4).toFloat()
        visibility = View.GONE
        importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO_HIDE_DESCENDANTS
        addView(icon, LayoutParams(ui.dp(22), ui.dp(22), Gravity.CENTER))
    }
    private val size = ui.dp(40).toFloat()
    private val enough = ui.dp(64).toFloat()

    private var fromX = 0f
    private var fromY = 0f
    private var lastY = 0f
    private var possible = false
    private var asked = false
    private var lifted = false
    private var gesture = 0
    /** Where the finger was when the page had nowhere left to go. */
    private var edge: Float? = null
    private var pulling = false
    private var ready = false

    /** On top of whatever was added before. */
    fun addBadge() = addView(badge, LayoutParams(size.toInt(), size.toInt(), Gravity.TOP or Gravity.CENTER_HORIZONTAL))

    /** From [PageView]. It comes a little after the movement it's about. */
    fun pageIsAtTop() {
        if (!possible || asked || lastY <= fromY || width == 0 || height == 0) return
        asked = true
        val now = gesture
        // All of it was a pull: the page was at its top from the start. Counting from there means
        // that a page that's slow to say so doesn't make the pull any longer.
        val from = fromY + slop
        mayPull(fromX / width, fromY / height) {
            if (it && possible && now == gesture) {
                edge = from
                if (lifted) flicked()
            }
        }
    }

    /** The finger was gone before the page had answered. A quick pull counts just the same. */
    private fun flicked() {
        possible = false
        if ((lastY - (edge ?: return)) / 2 >= enough) onRefresh()
    }

    // The page asks to keep the gesture as soon as it scrolls. It only loses one it can't use.
    override fun requestDisallowInterceptTouchEvent(no: Boolean) {}

    override fun onInterceptTouchEvent(e: MotionEvent): Boolean {
        when (e.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                fromX = e.x
                fromY = e.y
                lastY = e.y
                edge = null
                asked = false
                lifted = false
                gesture++
                pulling = false
                possible = canPull()
            }
            MotionEvent.ACTION_POINTER_DOWN, MotionEvent.ACTION_CANCEL -> possible = false
            MotionEvent.ACTION_UP -> lift(e)
            MotionEvent.ACTION_MOVE -> {
                lastY = e.y
                // Scrolled first: coming back to the top isn't asking for a refresh.
                if (e.y < fromY - slop) possible = false
                if (possible && edge != null && e.y - fromY > slop && e.y - fromY > 2 * abs(e.x - fromX)) {
                    pulling = true
                    ready = false
                    badge.animate().cancel()
                    icon.animate().cancel()
                    pull(far(e))
                    badge.visibility = View.VISIBLE
                }
            }
        }
        return pulling
    }

    private fun lift(e: MotionEvent) {
        lastY = e.y
        lifted = true
        if (e.y - fromY <= 2 * abs(e.x - fromX)) possible = false
        if (possible && edge != null) flicked()
    }

    @SuppressLint("ClickableViewAccessibility") // there's a Reload button for everyone who can't do this
    override fun onTouchEvent(e: MotionEvent): Boolean {
        if (!pulling) return false
        when (e.actionMasked) {
            MotionEvent.ACTION_MOVE -> pull(far(e))
            MotionEvent.ACTION_POINTER_DOWN, MotionEvent.ACTION_CANCEL -> drop(false)
            MotionEvent.ACTION_UP -> {
                // A quick one can end further than the last movement that was reported.
                pull(far(e))
                drop(ready)
            }
        }
        return true
    }

    private fun far(e: MotionEvent) = (e.y - (edge ?: e.y)) / 2

    private fun pull(by: Float) {
        val far = by.coerceIn(0f, enough * 1.4f)
        badge.translationY = far - size
        icon.rotation = far / enough * 270
        badge.alpha = (far / enough * 1.5f).coerceAtMost(1f)
        if (ready != far >= enough) {
            ready = !ready
            icon.imageTintList = ColorStateList.valueOf(if (ready) ui.p.accent else ui.p.muted)
            if (ready) performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK)
        }
    }

    private fun drop(refresh: Boolean) {
        pulling = false
        possible = false
        if (refresh) {
            icon.animate().rotationBy(360f).setDuration(500).start()
            onRefresh()
        }
        val out = badge.animate().setDuration(if (refresh) 500 else 150)
        (if (refresh) out.alpha(0f) else out.translationY(-size)).withEndAction {
            badge.visibility = View.GONE
            icon.imageTintList = ColorStateList.valueOf(ui.p.muted)
        }.start()
    }
}
