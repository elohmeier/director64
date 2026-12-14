package org.director64.tv;

import android.content.Context;
import android.view.MotionEvent;
import android.view.PointerIcon;
import android.view.SurfaceView;

/** Android draws standard mouse icons smoothly; authored cursors stay on stage. */
final class CursorSurface extends SurfaceView {
  private final PointerIcon[] iconCache = new PointerIcon[5];
  private PointerIcon icon;
  int kind = -1;
  int iconType = PointerIcon.TYPE_NULL;

  CursorSurface(Context context) {
    super(context);
    apply(-1);
  }

  void apply(int value) {
    if (value == kind && icon != null) return;
    kind = value;
    int slot;
    switch (value) {
      case 0: iconType = PointerIcon.TYPE_ARROW; slot = 0; break;
      case 1: iconType = PointerIcon.TYPE_TEXT; slot = 1; break;
      case 2:
      case 3: iconType = PointerIcon.TYPE_CROSSHAIR; slot = 2; break;
      case 4: iconType = PointerIcon.TYPE_WAIT; slot = 3; break;
      default: iconType = PointerIcon.TYPE_NULL; slot = 4; break;
    }
    PointerIcon cached = iconCache[slot];
    if (cached == null) {
      cached = PointerIcon.getSystemIcon(getContext(), iconType);
      iconCache[slot] = cached;
    }
    icon = cached;
    setPointerIcon(icon);
  }

  @Override public PointerIcon onResolvePointerIcon(MotionEvent event, int pointerIndex) {
    return icon; // null means default, so hiding uses the explicit TYPE_NULL icon.
  }
}
