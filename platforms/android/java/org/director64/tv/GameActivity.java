package org.director64.tv;

import android.app.Activity;
import android.app.AlertDialog;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.content.BroadcastReceiver;
import android.content.SharedPreferences;
import android.graphics.Color;
import android.hardware.input.InputManager;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.text.Editable;
import android.text.InputFilter;
import android.text.InputType;
import android.text.TextWatcher;
import android.view.InputDevice;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.SurfaceHolder;
import android.view.Surface;
import android.view.SurfaceView;
import android.view.View;
import android.view.ViewGroup;
import android.view.WindowManager;
import android.view.inputmethod.EditorInfo;
import android.widget.EditText;
import android.widget.FrameLayout;
import android.widget.TextView;
import android.widget.Toast;
import java.io.File;
import java.io.InputStream;
import java.io.FileOutputStream;
import java.nio.charset.StandardCharsets;
import java.util.regex.Pattern;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import org.json.JSONObject;

/**
 * Plays the APK's game: the native runtime draws the 640x480 stage into a 4:3 surface and runs at
 * the runtime's 60 Hz service clock (platforms/android/jni/main.c); this activity feeds it the
 * controllers, remote, mouse and keyboard, and shows the menu and text entry. The game's package
 * and asset packs ship as the APK's assets (assets/game/), its profile as assets/game/profile.json.
 */
public final class GameActivity extends Activity implements InputManager.InputDeviceListener {
  private static final int WIDTH = 640, HEIGHT = 480;

  // Serializes shutdown and recreation without joining a slow worker on the UI thread.
  private static final ExecutorService LIFECYCLE = Executors.newSingleThreadExecutor();

  private final Pads pads = new Pads();
  private final Handler handler = new Handler(Looper.getMainLooper());
  private Text text;
  private UserFiles userFiles;
  private CursorSurface stage;
  private int pointerSequence;
  private TextView overlay;
  private SharedPreferences preferences;
  private InputManager inputs;
  private boolean started, stopped, showDiagnostics, keyboardGame, german, paused = true;
  private volatile boolean destroyed;
  private Surface currentSurface;
  private int textRequest;
  private EditText textField;
  private AlertDialog textDialog;
  private AlertDialog dialog, keyEntry;
  private int mouseButtons;
  private String title;
  private boolean validation, recording, exporting;
  private String recordingSlug, recordingSource, recordingDate;
  private final java.util.ArrayDeque<JSONObject> recent = new java.util.ArrayDeque<>();
  private String validationBuild;
  private int validationStatus = -1;
  private String validationError = "";
  private BroadcastReceiver validationObserver;

  /** The stage, letterboxed to 4:3 on the screen. */
  private static final class Stage extends FrameLayout {
    final SurfaceView surface;

    Stage(Context context, SurfaceView surface) {
      super(context);
      this.surface = surface;
      addView(surface);
    }

    @Override
    protected void onLayout(boolean changed, int l, int t, int r, int b) {
      int width = r - l, height = b - t;
      int w = Math.min(width, height * 4 / 3), h = w * 3 / 4;
      int x = (width - w) / 2, y = (height - h) / 2;
      surface.layout(x, y, x + w, y + h);
      for (int i = 1; i < getChildCount(); i++) {
        View child = getChildAt(i);
        child.layout(x, y, x + child.getMeasuredWidth(), y + child.getMeasuredHeight());
      }
    }
  }

  @Override
  protected void onCreate(Bundle state) {
    super.onCreate(state);
    getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
    preferences = getSharedPreferences("player", MODE_PRIVATE);
    JSONObject profile;
    try (InputStream in = getAssets().open("game/profile.json")) {
      profile = new JSONObject(new String(Text.readAll(in), StandardCharsets.UTF_8));
    } catch (Exception error) {
      throw new IllegalStateException("this APK holds no game profile", error);
    }
    title = profile.optString("title");
    // Only the separate .validation APK observes runtime state. Production
    // intents can never enable it, and this transport accepts no game commands.
    validation = profile.optBoolean("validation", false)
        && getPackageName().endsWith(".validation")
        && (getApplicationInfo().flags & android.content.pm.ApplicationInfo.FLAG_DEBUGGABLE) != 0;
    validationBuild = profile.optString("validation_build");
    if (validation) {
      recording = getIntent().getBooleanExtra("record", false);
      recordingSlug = profile.optString("slug");
      recordingSource = profile.optString("source_sha256");
      recordingDate = new java.text.SimpleDateFormat("yyyy-MM-dd", java.util.Locale.ROOT)
          .format(new java.util.Date());
      validationObserver = new BroadcastReceiver() {
        @Override public void onReceive(Context context, Intent intent) { observeIntent(intent); }
      };
      IntentFilter filter = new IntentFilter(getPackageName() + ".OBSERVE");
      if (android.os.Build.VERSION.SDK_INT >= 33)
        registerReceiver(validationObserver, filter, Context.RECEIVER_EXPORTED);
      else registerReceiver(validationObserver, filter);
    }
    int version = profile.optInt("director_version");
    // From Director 7 on, scripts receive keys; ten takes German letters.
    keyboardGame = version >= 700;
    german = version >= 1000;
    System.loadLibrary(profile.optString("library"));
    userFiles = new UserFiles(this);

    stage = new CursorSurface(this);
    stage.getHolder().addCallback(
        new SurfaceHolder.Callback() {
          @Override
          public void surfaceCreated(SurfaceHolder holder) {}

          @Override
          public void surfaceChanged(SurfaceHolder holder, int format, int width, int height) {
            stage.apply(200);
            currentSurface = holder.getSurface();
            if (started) Native.surface(currentSurface);
          }

          @Override
          public void surfaceDestroyed(SurfaceHolder holder) {
            stage.apply(200);
            currentSurface = null;
            if (started) Native.surface(null);
          }
        });
    stage.setOnTouchListener((view, event) -> mouse(view, event));
    stage.setOnGenericMotionListener((view, event) -> mouse(view, event));
    Stage root = new Stage(this, stage);
    root.setBackgroundColor(Color.BLACK);
    root.setPointerIcon(android.view.PointerIcon.getSystemIcon(this,
        android.view.PointerIcon.TYPE_NULL));
    overlay = new TextView(this);
    overlay.setTextColor(Color.WHITE);
    overlay.setBackgroundColor(0x99000000);
    overlay.setTextSize(12);
    overlay.setPadding(12, 8, 12, 8);
    overlay.setVisibility(View.GONE);
    overlay.setLayoutParams(
        new ViewGroup.LayoutParams(ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT));
    root.addView(overlay);
    setContentView(root);
    immersive();

    inputs = (InputManager) getSystemService(INPUT_SERVICE);
    inputs.registerInputDeviceListener(this, handler);
    // The game's save image, in the app's own storage.
    String savePath = new File(getFilesDir(), "flash.bin").getAbsolutePath();
    float level = preferences.getFloat("volume", 0.8f);
    LIFECYCLE.execute(() -> {
      if (destroyed) return;
      text = new Text(getAssets(), new File(getCacheDir(), "fonts"));
      if (destroyed) return;
      if (validation) Native.validationRecord(recording ? 1 : 0);
      Native.start(this, getAssets(), savePath, level);
      handler.post(() -> {
        if (destroyed) return;
        started = true;
        if (recording) captureRecent();
        Native.surface(currentSurface);
        Native.hold(Native.HOLD_PAUSED, paused);
        observeIntent(getIntent());
      });
    });
    handler.postDelayed(this::tick, 1000);
  }

  private void observeIntent(Intent intent) {
    if (!validation || intent == null
        || !(getPackageName() + ".OBSERVE").equals(intent.getAction())) return;
    String token = intent.getStringExtra("token");
    if (token == null || !token.matches("[a-zA-Z0-9_-]{1,80}")) return;
    if (recording && intent.hasExtra("expected")) {
      if (!exporting && started) {
        exporting = true;
        Native.validationRecord(2);
        exportRecording(token, intent.getStringExtra("expected"), 0);
      }
    } else observe(token, 0);
  }

  private void captureRecent() {
    if (destroyed || stopped || android.os.Build.VERSION.SDK_INT < 24) return;
    if (currentSurface == null || !currentSurface.isValid() || paused) {
      handler.postDelayed(this::captureRecent, 250);
      return;
    }
    android.graphics.Bitmap image = android.graphics.Bitmap.createBitmap(
        320, 240, android.graphics.Bitmap.Config.ARGB_8888);
    try {
      android.view.PixelCopy.request(stage, image, result -> {
        if (result == android.view.PixelCopy.SUCCESS && !destroyed) {
          java.io.ByteArrayOutputStream bytes = new java.io.ByteArrayOutputStream();
          image.compress(android.graphics.Bitmap.CompressFormat.JPEG, 80, bytes);
          try {
            recent.add(new JSONObject().put("ms", android.os.SystemClock.uptimeMillis())
                .put("image", "data:image/jpeg;base64," +
                    android.util.Base64.encodeToString(bytes.toByteArray(), android.util.Base64.NO_WRAP)));
            if (recent.size() > 20) recent.removeFirst();
          } catch (org.json.JSONException ignored) { }
        }
        image.recycle();
        handler.postDelayed(this::captureRecent, 250);
      }, handler);
    } catch (IllegalArgumentException unavailable) {
      image.recycle();
      handler.postDelayed(this::captureRecent, 250);
    }
  }

  private void exportRecording(String token, String expected, int attempt) {
    if (destroyed) return;
    String result = Native.validationRecord(3);
    if (result == null && attempt < 200) {
      handler.postDelayed(() -> exportRecording(token, expected, attempt + 1), 50);
      return;
    }
    exporting = false;
    try {
      if (result == null) throw new java.io.IOException("no worker response");
      JSONObject report = new JSONObject().put("schema_version", 1).put("platform", "android")
          .put("game", recordingSlug).put("source_sha256", recordingSource)
          .put("date", recordingDate).put("build_id", validationBuild).put("expected", expected)
          .put("ms", android.os.SystemClock.uptimeMillis()).put("recent", new org.json.JSONArray(recent))
          .put("recording", new JSONObject(result)).put("state", new JSONObject(Native.validationState()));
      writeObservation(token, report);
    } catch (Exception error) {
      android.util.Log.e("director64", "recording export failed", error);
    }
  }

  private void observe(String token, int attempt) {
    if (!validation || destroyed) return;
    String snapshot = started ? Native.validationState() : null;
    if (snapshot == null && validationStatus < 0 && attempt < 200) {
      handler.postDelayed(() -> observe(token, attempt + 1), 50);
      return;
    }
    try {
      JSONObject observation = new JSONObject();
      observation.put("build_id", validationBuild);
      observation.put("state", snapshot == null ? JSONObject.NULL : new JSONObject(snapshot));
      String audio = started ? Native.validationAudio() : null;
      observation.put("audio", audio == null ? JSONObject.NULL : new JSONObject(audio));
      String video = started ? Native.validationVideo() : null;
      observation.put("video", video == null ? JSONObject.NULL : new JSONObject(video));
      observation.put("runtime_status", validationStatus);
      observation.put("runtime_error", validationError);
      observation.put("uptime_ms", android.os.SystemClock.uptimeMillis());
      observation.put("text_entry", textDialog != null && textDialog.isShowing());
      observation.put("dialog", dialog != null && dialog.isShowing());
      observation.put("has_surface", currentSurface != null);
      observation.put("paused", paused);
      observation.put("native_pointer_kind", stage.kind);
      observation.put("android_pointer_icon", stage.iconType);
      observation.put("document_id", userFiles == null ? 0 : userFiles.requestId());
      observation.put("document_kind", userFiles == null ? 0 : userFiles.requestKind());
      int[] location = new int[2];
      stage.getLocationOnScreen(location);
      observation.put("surface", new org.json.JSONArray(new int[] {
          location[0], location[1], stage.getWidth(), stage.getHeight()}));
      writeObservation(token, observation);
    } catch (Exception error) {
      android.util.Log.e("director64", "validation observation failed", error);
    }
  }

  private void writeObservation(String token, JSONObject observation) throws java.io.IOException {
      File directory = new File(getFilesDir(), "validation");
      if (!directory.isDirectory() && !directory.mkdirs())
        throw new java.io.IOException("cannot create validation directory");
      File temporary = new File(directory, token + ".tmp");
      try (FileOutputStream out = new FileOutputStream(temporary)) {
        out.write(observation.toString().getBytes(StandardCharsets.UTF_8));
      }
      if (!temporary.renameTo(new File(directory, token + ".json")))
        throw new java.io.IOException("cannot publish validation observation");
  }

  private void immersive() {
    getWindow()
        .getDecorView()
        .setSystemUiVisibility(
            View.SYSTEM_UI_FLAG_FULLSCREEN
                | View.SYSTEM_UI_FLAG_HIDE_NAVIGATION
                | View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY
                | View.SYSTEM_UI_FLAG_LAYOUT_FULLSCREEN
                | View.SYSTEM_UI_FLAG_LAYOUT_HIDE_NAVIGATION);
  }

  // Once a second: the diagnostics line and idle remotes.
  private void tick() {
    if (stopped) return;
    if (started) pads.expire(android.os.SystemClock.uptimeMillis());
    if (started && showDiagnostics) {
      overlay.setText(Native.diagnostics() + "\n" + pads.describe() + pads.lastInputText());
      overlay.measure(0, 0);
      overlay.requestLayout();
    }
    handler.postDelayed(this::tick, 1000);
  }

  @Override
  protected void onResume() {
    super.onResume();
    immersive();
    paused = false;
    if (started) Native.hold(Native.HOLD_PAUSED, false);
  }

  @Override
  protected void onPause() {
    paused = true;
    if (started) {
      Native.hold(Native.HOLD_PAUSED, true);
      Keys.releaseAll();
      pads.release();
      Native.mouse(0, 0, 0, false, false);
      mouseButtons = 0;
    }
    super.onPause();
  }

  @Override
  protected void onDestroy() {
    if (userFiles != null) userFiles.close();
    destroyed = stopped = true;
    if (started) { Keys.releaseAll(); pads.release(); }
    started = false;
    handler.removeCallbacksAndMessages(null);
    if (validationObserver != null) unregisterReceiver(validationObserver);
    if (inputs != null) inputs.unregisterInputDeviceListener(this);
    boolean finishing = isFinishing();
    LIFECYCLE.execute(() -> {
      Native.stop();
      if (finishing) android.os.Process.killProcess(android.os.Process.myPid());
    });
    super.onDestroy();
  }

  // ---- Input ----

  private static boolean opensMenu(int keyCode) {
    return keyCode == KeyEvent.KEYCODE_BACK
        || keyCode == KeyEvent.KEYCODE_MENU
        || keyCode == KeyEvent.KEYCODE_BUTTON_MODE
        || keyCode == KeyEvent.KEYCODE_BUTTON_SELECT
        || keyCode == KeyEvent.KEYCODE_ESCAPE;
  }

  @Override
  public boolean dispatchKeyEvent(KeyEvent event) {
    if (!started || paused) return super.dispatchKeyEvent(event);
    if (dialog != null && dialog.isShowing()) return super.dispatchKeyEvent(event);
    int code = event.getKeyCode();
    if (code == KeyEvent.KEYCODE_VOLUME_UP
        || code == KeyEvent.KEYCODE_VOLUME_DOWN
        || code == KeyEvent.KEYCODE_VOLUME_MUTE
        || code == KeyEvent.KEYCODE_HOME) return super.dispatchKeyEvent(event);
    InputDevice device = event.getDevice();
    // A real keyboard types into games that read keys (Escape included);
    // the remote's Back still opens the menu.
    if (keyboardGame && Pads.isKeyboard(device) && Keys.forward(event)) return true;
    if (opensMenu(code)) {
      if (event.getAction() == KeyEvent.ACTION_UP) showMenu();
      return true;
    }
    if (pads.key(event)) return true;
    return super.dispatchKeyEvent(event);
  }

  @Override
  public boolean dispatchGenericMotionEvent(MotionEvent event) {
    if (!started || paused) return super.dispatchGenericMotionEvent(event);
    if (dialog != null && dialog.isShowing()) return super.dispatchGenericMotionEvent(event);
    if (pads.motion(event)) return true;
    return super.dispatchGenericMotionEvent(event);
  }

  // A mouse over the stage, in 640x480 units the runtime maps to its stage;
  // a touch is a click.
  private boolean mouse(View view, MotionEvent event) {
    if (!started || paused || view.getWidth() == 0 || view.getHeight() == 0) return false;
    int x = (int) (event.getX() * WIDTH / view.getWidth());
    int y = (int) (event.getY() * HEIGHT / view.getHeight());
    int action = event.getActionMasked();
    boolean physical = event.isFromSource(InputDevice.SOURCE_MOUSE)
        || event.isFromSource(InputDevice.SOURCE_TOUCHPAD)
        || (event.getPointerCount()>0 && event.getToolType(0) == MotionEvent.TOOL_TYPE_MOUSE);
    if (physical) {
      int state = event.getButtonState();
      mouseButtons =
          ((state & MotionEvent.BUTTON_PRIMARY) != 0 ? Pads.A : 0)
              | ((state & MotionEvent.BUTTON_SECONDARY) != 0 ? Pads.B : 0);
      if (action == MotionEvent.ACTION_DOWN && mouseButtons == 0) mouseButtons = Pads.A;
      if (action == MotionEvent.ACTION_UP) mouseButtons = 0;
    } else {
      mouseButtons =
          action == MotionEvent.ACTION_DOWN || action == MotionEvent.ACTION_MOVE ? Pads.A : 0;
    }
    boolean inside = action != MotionEvent.ACTION_HOVER_EXIT
        && action != MotionEvent.ACTION_CANCEL;
    Native.mouse(x, y, mouseButtons, inside, physical);
    return true;
  }

  @Override
  public void onInputDeviceAdded(int deviceId) {}

  @Override
  public void onInputDeviceRemoved(int deviceId) {
    if (started) { Keys.releaseDevice(deviceId); pads.removed(deviceId); }
  }

  @Override
  public void onInputDeviceChanged(int deviceId) {
    if (started) { Keys.releaseDevice(deviceId); pads.removed(deviceId); }
  }

  // ---- Dialogs: each holds the game while it is open ----

  private void opened(AlertDialog shown, int hold) {
    dialog = shown;
    Native.hold(hold, true);
    Keys.releaseAll();
    pads.release();
  }

  private void showMenu() {
    if (!started || stopped || (dialog != null && dialog.isShowing())) return;
    int percent = Math.round(preferences.getFloat("volume", 0.8f) * 100);
    String[] items = {
      getString(R.string.menu_resume),
      getString(R.string.menu_louder, percent),
      getString(R.string.menu_quieter, percent),
      getString(showDiagnostics ? R.string.menu_hide_diagnostics : R.string.menu_diagnostics),
      getString(R.string.menu_controls),
      getString(R.string.menu_quit),
    };
    AlertDialog menu =
        new AlertDialog.Builder(this)
            .setTitle(title)
            .setItems(
                items,
                (d, which) -> {
                  switch (which) {
                    case 1:
                    case 2:
                      float level = preferences.getFloat("volume", 0.8f) + (which == 1 ? 0.1f : -0.1f);
                      level = Math.max(0, Math.min(1, Math.round(level * 10) / 10f));
                      preferences.edit().putFloat("volume", level).apply();
                      Native.volume(level);
                      handler.post(this::showMenu);
                      break;
                    case 3:
                      showDiagnostics = !showDiagnostics;
                      overlay.setVisibility(showDiagnostics ? View.VISIBLE : View.GONE);
                      break;
                    case 4:
                      handler.post(this::showControls);
                      break;
                    case 5:
                      finish();
                      break;
                    default:
                      break;
                  }
                })
            .create();
    menu.setOnDismissListener(d -> { if (started) Native.hold(Native.HOLD_MENU, false); });
    opened(menu, Native.HOLD_MENU);
    menu.show();
  }

  private void showControls() {
    AlertDialog controls =
        new AlertDialog.Builder(this)
            .setTitle(R.string.menu_controls)
            .setMessage(getString(R.string.controls_text) + "\n\n" + pads.describe())
            .setPositiveButton(android.R.string.ok, null)
            .create();
    controls.setOnDismissListener(d -> { if (started) Native.hold(Native.HOLD_MENU, false); });
    opened(controls, Native.HOLD_MENU);
    controls.show();
  }

  // ---- Called by the game thread ----

  void pointerChanged(int sequence, int kind) {
    handler.post(() -> {
      if (destroyed || sequence < pointerSequence || !Native.pointerCurrent(sequence, kind)) return;
      pointerSequence = sequence;
      stage.apply(kind);
      Native.pointerReady(sequence, kind);
    });
  }

  /** Each character's box in a text box (Text.layout). */
  short[] layout(
      byte[] utf8, int width, int height, int font, int size, int align, int ascent, int lineHeight, int face) {
    return text.layout(utf8, width, height, font, size, align, ascent, lineHeight, face);
  }

  /** A text box's coverage plane (Text.rasterize). */
  byte[] rasterize(
      byte[] utf8, int width, int height, int font, int size, int align, int ascent, int lineHeight, int face) {
    return text.rasterize(utf8, width, height, font, size, align, ascent, lineHeight, face);
  }

  short[] layoutRich(byte[] utf8,int width,int height,int[] styles) {
    return text.layoutRich(utf8,width,height,styles);
  }
  byte[] rasterizeRich(byte[] utf8,int width,int height,int[] styles) {
    return text.rasterizeRich(utf8,width,height,styles);
  }

  /**
   * Text entry over an editable field, in the TV's own keyboard. Field text is
   * windows-1252: printable ASCII except the double quote everywhere, German letters on Director
   * 10, at most 20 characters. An edit (keys false) holds the game until it is committed or
   * cancelled. A key field (Mucklas' name) instead takes each character as the game's key presses
   * while the game runs, so its own handlers check and sound them; OK closes the keyboard, and
   * the game closes it once it is done with the field.
   */
  void openTextEntry(
      int request, byte[] value, int left, int top, int right, int bottom, boolean keys) {
    String current = new String(value, StandardCharsets.UTF_8);
    handler.post(
        () -> {
          if (stopped || destroyed) return;
          textRequest = request;
          Pattern allowed =
              Pattern.compile(german ? "^[\\x20-\\x21\\x23-\\x7eÄÖÜßäöü]*$" : "^[\\x20-\\x21\\x23-\\x7e]*$");
          EditText field = new EditText(this);
          field.setSingleLine(true);
          field.setInputType(InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS);
          // The dialog stays in view above the keyboard.
          field.setImeOptions(EditorInfo.IME_ACTION_DONE | EditorInfo.IME_FLAG_NO_EXTRACT_UI);
          InputFilter length = new InputFilter.LengthFilter(20);
          // Letters, digits, space and -_. : what the games' name fields accept.
          InputFilter typable =
              (source, start, end, dest, dstart, dend) -> {
                StringBuilder kept = new StringBuilder();
                for (int i = start; i < end; i++) {
                  char c = source.charAt(i);
                  if (c < 128 && (Character.isLetterOrDigit(c) || " -_.".indexOf(c) >= 0)) kept.append(c);
                }
                return kept.length() == end - start ? null : kept;
              };
          field.setFilters(keys ? new InputFilter[] {length, typable} : new InputFilter[] {length});
          field.setText(current);
          field.setSelection(current.length());
          AlertDialog.Builder builder =
              new AlertDialog.Builder(this)
                  .setTitle(R.string.text_title)
                  .setView(field)
                  .setPositiveButton(android.R.string.ok, null);
          if (!keys) builder.setNegativeButton(android.R.string.cancel, (d, w) -> Native.cancelText(request));
          AlertDialog entry = builder.create();
          entry.setOnCancelListener(d -> Native.cancelText(request));
          Runnable commit;
          if (keys) {
            // Each edit reaches the game as the keys that make it: deletes
            // back to where the text changed, then the new characters.
            field.addTextChangedListener(
                new TextWatcher() {
                  String typed = current;

                  @Override
                  public void beforeTextChanged(CharSequence s, int start, int count, int after) {}

                  @Override
                  public void onTextChanged(CharSequence s, int start, int before, int count) {}

                  @Override
                  public void afterTextChanged(Editable s) {
                    String now = s.toString();
                    int same = 0;
                    while (same < typed.length() && same < now.length()
                        && typed.charAt(same) == now.charAt(same)) same++;
                    for (int i = same; i < typed.length(); i++) Native.typeKey(request, 8);
                    for (int i = same; i < now.length(); i++) Native.typeKey(request, now.charAt(i));
                    typed = now;
                  }
                });
            entry.setOnDismissListener(d -> Native.cancelText(request));
            commit = entry::dismiss;
            keyEntry = entry;
          } else {
            commit =
                () -> {
                  if (!field.isEnabled()) return;
                  String typed = field.getText().toString();
                  if (!allowed.matcher(typed).matches() || typed.length() > 20) {
                    field.setError(getString(R.string.text_bad_character));
                  } else if (Native.commitText(request, typed.getBytes(StandardCharsets.UTF_8))) {
                    field.setEnabled(false);
                    entry.getButton(AlertDialog.BUTTON_POSITIVE).setEnabled(false);
                  } else {
                    field.setError(getString(R.string.text_refused));
                  }
                };
          }
          field.setOnEditorActionListener(
              (v, action, event) -> {
                commit.run();
                return true;
              });
          entry.setOnShowListener(
              d -> {
                entry.getButton(AlertDialog.BUTTON_POSITIVE).setOnClickListener(v -> commit.run());
                field.requestFocus();
                entry.getWindow()
                    .setSoftInputMode(WindowManager.LayoutParams.SOFT_INPUT_STATE_ALWAYS_VISIBLE);
              });
          if (dialog != null && dialog.isShowing()) dialog.dismiss();
          dialog = textDialog = entry;
          textField = field;
          Keys.releaseAll();
          pads.release();
          entry.show();
        });
  }

  /** The game is done with its key field: the keyboard closes. */
  void closeTextEntry(int request) {
    handler.post(
        () -> {
          if (destroyed || request != textRequest) return;
          if (keyEntry != null && keyEntry.isShowing()) keyEntry.dismiss();
          keyEntry = null;
        });
  }

  /** Acceptance is posted by the game worker; the UI never waits on engine work. */
  void textCommitted(int request, boolean accepted) {
    handler.post(() -> {
      if (destroyed || request != textRequest || textDialog == null || !textDialog.isShowing()) return;
      if (accepted) textDialog.dismiss();
      else {
        textField.setEnabled(true);
        textDialog.getButton(AlertDialog.BUTTON_POSITIVE).setEnabled(true);
        textField.setError(getString(R.string.text_refused));
      }
    });
  }

  void gameStopped(int status, byte[] message) {
    String error = new String(message, StandardCharsets.UTF_8);
    if (status == 2) {
      android.util.Log.i("director64", "DIRECTOR64 GAME_STOPPED status=2");
    } else {
      android.util.Log.e("director64",
          "DIRECTOR64 GAME_STOPPED status=" + status + " error=" + error);
    }
    handler.post(
        () -> {
          validationStatus = status;
          validationError = error;
          if (destroyed || isFinishing()) return;
          if (dialog != null && dialog.isShowing()) dialog.dismiss();
          AlertDialog.Builder builder =
              new AlertDialog.Builder(this)
                  .setTitle(status == 2 ? R.string.game_ended : R.string.game_stopped)
                  .setCancelable(false)
                  .setPositiveButton(R.string.close, (d, w) -> finish());
          if (status != 2) builder.setMessage(error + "\n\n" + getString(R.string.saves_kept));
          dialog = builder.create();
          dialog.show();
        });
  }

  void printRequested(int document) {
    handler.post(() -> { if (!destroyed) userFiles.legacyPrint(document); });
  }

  void userRequested(int id, int kind, byte[] title, byte[] name, byte[] filter, byte[] data) {
    handler.post(() -> { if (!destroyed) userFiles.request(id, kind, title, name, filter, data); });
  }

  void fileReplyResult(int id, int kind, boolean accepted) {
    handler.post(() -> { if (!destroyed) userFiles.replyResult(id, kind, accepted); });
  }

  @Override protected void onActivityResult(int requestCode, int resultCode, Intent data) {
    super.onActivityResult(requestCode, resultCode, data);
    if (userFiles != null) userFiles.result(requestCode, resultCode, data);
  }

  void saveCommitted(boolean ok) {
    if (!ok)
      handler.post(() -> { if (!destroyed) Toast.makeText(this, R.string.save_failed, Toast.LENGTH_LONG).show(); });
  }
}
