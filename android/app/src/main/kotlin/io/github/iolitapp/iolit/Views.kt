package io.github.iolitapp.iolit

import android.animation.ValueAnimator
import android.content.Context
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.RippleDrawable
import android.graphics.drawable.StateListDrawable
import android.content.res.ColorStateList
import android.view.Gravity
import android.view.View
import android.view.accessibility.AccessibilityNodeInfo
import android.widget.Button
import android.widget.LinearLayout
import android.widget.Switch
import android.widget.TextView

/** Colours of the desktop window, `ui/src/style.css`. */
object Palette {
    val brand = Color.parseColor("#32216B")
    val track = Color.parseColor("#0B0718")
    val onBrand = Color.parseColor("#F4F1FF")
    val onBrand2 = Color.parseColor("#ADF4F1FF")
    val panel = Color.parseColor("#0F0F11")
    val raise = Color.parseColor("#1F1F22")
    val text = Color.parseColor("#F2F2F3")
    val text2 = Color.parseColor("#A1A1A8")
    val accent = Color.parseColor("#AD9BFF")
    val ok = Color.parseColor("#5FD39A")
    val red = Color.parseColor("#FF7A6E")
}

fun Context.dp(value: Int) = (value * resources.displayMetrics.density).toInt()

fun Context.shape(color: Int, radius: Int, border: Int = Color.TRANSPARENT) = GradientDrawable().apply {
    setColor(color)
    cornerRadius = dp(radius).toFloat()
    setStroke(dp(2), border)
}

/** The same shape with a visible frame under a TV remote or a keyboard. */
fun Context.focusable(color: Int, radius: Int) = RippleDrawable(
    ColorStateList.valueOf(Color.parseColor("#33FFFFFF")),
    StateListDrawable().apply {
        addState(intArrayOf(android.R.attr.state_focused), shape(color, radius, Palette.accent))
        addState(intArrayOf(), shape(color, radius))
    },
    shape(Color.WHITE, radius),
)

fun Context.label(size: Float, color: Int, bold: Boolean = false) = TextView(this).apply {
    textSize = size
    setTextColor(color)
    if (bold) typeface = Typeface.create("sans-serif-medium", Typeface.NORMAL)
    setLineSpacing(0f, 1.1f)
}

fun Context.button(text: Int, color: Int = Palette.raise, onClick: () -> Unit) = Button(this).apply {
    setText(text)
    isAllCaps = false
    textSize = 15f
    stateListAnimator = null
    minHeight = context.dp(48)
    gravity = Gravity.CENTER
    setPadding(context.dp(20), 0, context.dp(20), 0)
    setTextColor(Palette.text)
    background = context.focusable(color, 14)
    setOnClickListener { onClick() }
}

fun Context.card() = LinearLayout(this).apply {
    orientation = LinearLayout.VERTICAL
    background = context.shape(Palette.panel, 24)
    setPadding(context.dp(22), context.dp(22), context.dp(22), context.dp(22))
}

/** The big switch of the desktop window. */
class Toggle(context: Context) : View(context) {
    private val paint = Paint(Paint.ANTI_ALIAS_FLAG)
    private var place = 0f
    var on = false
        set(value) {
            if (field == value) return
            field = value
            ValueAnimator.ofFloat(place, if (value) 1f else 0f).apply {
                duration = 180
                addUpdateListener { place = it.animatedValue as Float; invalidate() }
            }.start()
        }

    init {
        isFocusable = true
        isClickable = true
        // The accent frame is drawn here.
        defaultFocusHighlightEnabled = false
        contentDescription = context.getString(R.string.toggle)
    }

    override fun onMeasure(widthMeasureSpec: Int, heightMeasureSpec: Int) =
        setMeasuredDimension(context.dp(104), context.dp(60))

    override fun onDraw(canvas: Canvas) {
        val (w, h) = width.toFloat() to height.toFloat()
        val edge = context.dp(3).toFloat()
        if (isFocused) {
            paint.color = Palette.accent
            canvas.drawRoundRect(0f, 0f, w, h, h / 2, h / 2, paint)
        }
        paint.color = if (on) Palette.track else Palette.raise
        canvas.drawRoundRect(edge, edge, w - edge, h - edge, h / 2, h / 2, paint)
        val radius = h / 2 - context.dp(10)
        paint.color = if (on) Palette.onBrand else Palette.text2
        canvas.drawCircle(h / 2 + (w - h) * place, h / 2, radius, paint)
    }

    override fun onInitializeAccessibilityNodeInfo(info: AccessibilityNodeInfo) {
        super.onInitializeAccessibilityNodeInfo(info)
        info.className = Switch::class.java.name
        info.isCheckable = true
        @Suppress("DEPRECATION")
        info.isChecked = on
    }
}
