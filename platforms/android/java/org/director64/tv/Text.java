package org.director64.tv;

import android.content.res.AssetManager;
import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.Paint;
import android.graphics.PorterDuff;
import android.graphics.Typeface;
import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.nio.ByteBuffer;
import java.nio.charset.StandardCharsets;
import java.security.MessageDigest;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.Iterator;
import java.util.List;
import java.util.Map;
import java.util.regex.Pattern;
import org.json.JSONArray;
import org.json.JSONObject;

/**
 * Text boxes as coverage planes, set the way the browser player sets them on a canvas
 * (platforms/web/site/player.js textRasterizer). Text without an authored style prints in the
 * builtin monospace font, monogram (CC0), at 11 px ascent and 13 px lines, on or off per pixel. A styled member sets in the game's own font, recovered
 * from the disc or the port's substitute, at its authored size, alignment, ascent and line height.
 */
final class Text {
  private static final Pattern NEWLINES = Pattern.compile("\r\n|\r|\n");
  private static final Pattern AFTER_SPACE = Pattern.compile("(?<= )");

  private final Map<Integer, Typeface> fonts = new HashMap<>();
  private final Typeface monogram;
  private final float monogramSize;
  private final Paint paint = new Paint(Paint.ANTI_ALIAS_FLAG);
  private RuntimeException loadError;
  private Bitmap alphaScratch;
  private Canvas alphaCanvas;
  private ByteBuffer alphaBuffer;
  private int alphaScratchW, alphaScratchH;
  private Bitmap argbScratch;
  private Canvas argbCanvas;
  private int[] argbPixels;
  private int argbScratchW, argbScratchH;

  Text(AssetManager assets, File cache) {
    monogram = Typeface.createFromAsset(assets, "monogram.ttf");
    paint.setTypeface(monogram);
    paint.setTextSize(16);
    float ascent16 = -paint.getFontMetrics().ascent;
    monogramSize = Math.max(1, Math.round(16 * 11 / (ascent16 > 0 ? ascent16 : 16)));
    try {
      loadFonts(assets, cache);
    } catch (Exception error) {
      loadError = new IllegalStateException("game fonts could not be loaded", error);
    }
  }

  // The fonts pack: each font by the number styles name it with. A typeface
  // loads from a file, so each is written to the cache once.
  private void loadFonts(AssetManager assets, File cache) throws Exception {
    JSONObject entries;
    byte[] blob;
    try (InputStream index = assets.open("game/fonts.json");
        InputStream data = assets.open("game/fonts.bin")) {
      JSONObject pack = new JSONObject(new String(readAll(index), StandardCharsets.UTF_8));
      if (pack.getInt("version") != 1 || !pack.getString("blob").equals("fonts"))
        throw new IOException("fonts.json is not a version 1 fonts pack index");
      entries = pack.getJSONObject("entries");
      blob = readAll(data);
    }
    cache.mkdirs();
    for (Iterator<String> names = entries.keys(); names.hasNext(); ) {
      String name = names.next();
      JSONArray at = entries.getJSONArray(name);
      int offset = at.getInt(0), length = at.getInt(1);
      if (offset < 0 || length <= 0 || (long) offset + length > blob.length)
        throw new IOException("font " + name + " is outside its asset pack");
      MessageDigest hash = MessageDigest.getInstance("SHA-256");
      hash.update(blob, offset, length);
      StringBuilder digest = new StringBuilder();
      for (byte value : hash.digest()) digest.append(String.format(java.util.Locale.ROOT, "%02x", value & 255));
      // Equal byte counts do not identify a font across game/package updates.
      File file = new File(cache, "font-" + name + "-" + digest + ".ttf");
      if (!file.exists() || file.length() != length) {
        try (FileOutputStream out = new FileOutputStream(file)) {
          out.write(blob, offset, length);
        }
      }
      fonts.put(Integer.parseInt(name), Typeface.createFromFile(file));
    }
  }

  private Typeface typeface(int font, int size) {
    if (loadError != null) throw loadError;
    if (size == 0) return null;
    Typeface face = fonts.get(font);
    if (face == null) throw new IllegalStateException("missing authored font " + font + " at size " + size);
    return face;
  }

  // Director wraps a text member's paragraphs at its box width, on spaces.
  private List<String> lines(String text, int width) {
    List<String> out = new ArrayList<>();
    for (String paragraph : NEWLINES.split(text, -1)) {
      StringBuilder line = new StringBuilder();
      for (String word : AFTER_SPACE.split(paragraph)) {
        if (line.length() > 0 && paint.measureText(line + stripEnd(word)) > width) {
          out.add(line.toString());
          line.setLength(0);
        }
        line.append(word);
        while (line.length() > 1 && paint.measureText(stripEnd(line.toString())) > Math.max(1, width)) {
          int prefix = wrapPrefix(line.toString(), width);
          if (prefix == line.length()) break;
          out.add(line.substring(0, prefix));
          line.delete(0, prefix);
        }
      }
      out.add(line.toString());
    }
    return out;
  }

  /**
   * Each character's box as rasterize sets it: x, y, width, height per UTF-16 unit (player.js
   * layout).
   */
  synchronized short[] layout(
      byte[] utf8, int width, int height, int font, int size, int align, int ascent, int lineHeight, int face) {
    String text = new String(utf8, StandardCharsets.UTF_8);
    short[] boxes = new short[text.length() * 4];
    Typeface type = typeface(font, size);
    paint.setFakeBoldText((face & 1) != 0);
    paint.setTextSkewX((face & 2) != 0 ? -0.25f : 0);
    paint.setUnderlineText((face & 4) != 0);
    paint.setStrikeThruText((face & 8) != 0);
    List<int[]> starts = new ArrayList<>();
    List<String> rows = new ArrayList<>();
    int step;
    if (type == null) {
      paint.setTypeface(monogram);
      paint.setTextSize(monogramSize);
      step = 13;
      int at = 0;
      for (String row : NEWLINES.split(text, -1)) {
        rows.add(row);
        starts.add(new int[] {at});
        at += row.length();
        if (at < text.length()) at += text.startsWith("\r\n", at) ? 2 : 1;
      }
    } else {
      paint.setTypeface(type);
      paint.setTextSize(size);
      step = lineHeight > 0 ? lineHeight : Math.round(size * 1.2f);
      int start = 0;
      while (true) {
        int end = start;
        while (end < text.length() && text.charAt(end) != '\r' && text.charAt(end) != '\n') end++;
        StringBuilder line = new StringBuilder();
        int lineStart = start, at = start;
        for (String word : AFTER_SPACE.split(text.substring(start, end))) {
          if (line.length() > 0 && paint.measureText(line + stripEnd(word)) > width) {
            rows.add(line.toString());
            starts.add(new int[] {lineStart});
            line.setLength(0);
            lineStart = at;
          }
          line.append(word);
          while (line.length() > 1 && paint.measureText(stripEnd(line.toString())) > Math.max(1, width)) {
            int prefix = wrapPrefix(line.toString(), width);
            if (prefix == line.length()) break;
            rows.add(line.substring(0, prefix));
            starts.add(new int[] {lineStart});
            line.delete(0, prefix);
            lineStart += prefix;
          }
          at += word.length();
        }
        rows.add(line.toString());
        starts.add(new int[] {lineStart});
        if (end >= text.length()) break;
        start = end + (text.startsWith("\r\n", end) ? 2 : 1);
      }
    }
    for (int row = 0; row < rows.size(); row++) {
      String line = rows.get(row);
      float shown = paint.measureText(stripEnd(line));
      float offset = type == null ? 0 : align == 1 ? (width - shown) / 2 : align == 2 ? width - shown : 0;
      int start = starts.get(row)[0];
      float[] advances = new float[line.length()];
      paint.getTextWidths(line, advances);
      float pen = offset;
      for (int k = 0; k < line.length() && start + k < text.length(); k++) {
        float left = pen;
        float right = pen + advances[k];
        pen = right;
        int at = (start + k) * 4;
        boxes[at] = (short) Math.round(left);
        boxes[at + 1] = (short) (row * step);
        boxes[at + 2] = (short) Math.max(1, Math.round(right - left));
        boxes[at + 3] = (short) step;
      }
    }
    return boxes;
  }

  // Keep surrogate pairs together when a single long word wraps.
  private int wrapPrefix(String text, int width) {
    int end = 0;
    while (end < text.length()) {
      int next = end + Character.charCount(text.codePointAt(end));
      if (end > 0 && paint.measureText(text, 0, next) > Math.max(1, width)) break;
      end = next;
    }
    return end;
  }

  private static String stripEnd(String s) {
    int end = s.length();
    while (end > 0 && Character.isWhitespace(s.charAt(end - 1))) end--;
    return s.substring(0, end);
  }

  synchronized byte[] rasterize(
      byte[] utf8, int width, int height, int font, int size, int align, int ascent, int lineHeight, int face) {
    String text = new String(utf8, StandardCharsets.UTF_8);
    Typeface type = typeface(font, size);
    paint.setFakeBoldText((face & 1) != 0);
    paint.setTextSkewX((face & 2) != 0 ? -0.25f : 0);
    paint.setUnderlineText((face & 4) != 0);
    paint.setStrikeThruText((face & 8) != 0);
    if (alphaScratch == null || alphaScratchW != width || alphaScratchH != height) {
      if (alphaScratch != null) alphaScratch.recycle();
      alphaScratch = Bitmap.createBitmap(width, height, Bitmap.Config.ALPHA_8);
      alphaCanvas = new Canvas(alphaScratch);
      alphaBuffer = ByteBuffer.allocate(alphaScratch.getRowBytes() * height);
      alphaScratchW = width;
      alphaScratchH = height;
    }
    Bitmap bitmap = alphaScratch;
    Canvas canvas = alphaCanvas;
    canvas.drawColor(Color.TRANSPARENT, PorterDuff.Mode.CLEAR);
    paint.setColor(Color.WHITE);
    boolean builtin = type == null;
    if (builtin) {
      paint.setTypeface(monogram);
      paint.setTextSize(monogramSize);
      paint.setTextAlign(Paint.Align.LEFT);
      String[] rows = NEWLINES.split(text, -1);
      for (int i = 0; i < rows.length; i++) canvas.drawText(rows[i], 0, 12 + i * 13, paint);
    } else {
      paint.setTypeface(type);
      paint.setTextSize(size);
      int baseline = ascent > 0 ? ascent : Math.round(size * 0.8f);
      int step = lineHeight > 0 ? lineHeight : Math.round(size * 1.2f);
      paint.setTextAlign(
          align == 1 ? Paint.Align.CENTER : align == 2 ? Paint.Align.RIGHT : Paint.Align.LEFT);
      float x = align == 1 ? width / 2f : align == 2 ? width : 0;
      List<String> rows = lines(text, width);
      for (int i = 0; i < rows.size(); i++)
        canvas.drawText(stripEnd(rows.get(i)), x, baseline + i * step, paint);
    }
    alphaBuffer.clear();
    bitmap.copyPixelsToBuffer(alphaBuffer);
    byte[] rows = alphaBuffer.array();
    byte[] coverage = new byte[width * height];
    int stride = rows.length / height;
    for (int y = 0; y < height; y++) {
      for (int x = 0; x < width; x++) {
        int alpha = rows[y * stride + x] & 0xff;
        // A pixel font: coverage is on or off.
        coverage[y * width + x] = (byte) (builtin ? (alpha >= 128 ? 255 : 0) : alpha);
      }
    }
    return coverage;
  }

  private void richPaint(RichText.Style style) {
    int size=style.size==0?12:style.size;
    paint.setTypeface(typeface(style.font,size));paint.setTextSize(size);
    paint.setFakeBoldText((style.face&1)!=0);paint.setTextSkewX((style.face&2)!=0?-.25f:0);
    paint.setUnderlineText((style.face&4)!=0);paint.setStrikeThruText((style.face&8)!=0);
    paint.setTextAlign(Paint.Align.LEFT);paint.setColor(0xff000000|style.color);
  }
  private RichText.Plan formatted(byte[] utf8,int width,int[] styles,boolean includeBoxes) {
    int[] normalized=styles.clone();
    for(int at=0;at<normalized.length;at+=10)if(normalized[at+5]<=0||normalized[at+6]<=0) {
      richPaint(new RichText.Style(normalized,at));Paint.FontMetrics metrics=paint.getFontMetrics();
      int ascent=Math.round(-metrics.ascent),descent=Math.round(metrics.descent),leading=Math.round(metrics.leading);
      if(normalized[at+5]<=0)normalized[at+5]=ascent;
      if(normalized[at+6]<=0)normalized[at+6]=Math.max(1,ascent+descent+leading);
    }
    return RichText.layout(new String(utf8,StandardCharsets.UTF_8),width,normalized,(value,style)->{
      richPaint(style);return paint.measureText(value);
    },includeBoxes);
  }
  synchronized short[] layoutRich(byte[] utf8,int width,int height,int[] styles) {
    return formatted(utf8,width,styles,true).boxes;
  }
  synchronized byte[] rasterizeRich(byte[] utf8,int width,int height,int[] styles) {
    RichText.Plan plan=formatted(utf8,width,styles,false);
    if (argbScratch == null || argbScratchW != width || argbScratchH != height) {
      if (argbScratch != null) argbScratch.recycle();
      argbScratch = Bitmap.createBitmap(width, height, Bitmap.Config.ARGB_8888);
      argbCanvas = new Canvas(argbScratch);
      argbPixels = new int[width * height];
      argbScratchW = width;
      argbScratchH = height;
    }
    Bitmap bitmap = argbScratch;
    Canvas canvas = argbCanvas;
    canvas.drawColor(Color.TRANSPARENT,PorterDuff.Mode.CLEAR);
    for(RichText.Part part:plan.parts)if(part.y<height) {
      richPaint(part.style);
      if(part.style.charSpacing!=0) {
        int ordinal=0;
        for(int at=0;at<part.text.length();) {
          int count=Character.charCount(part.text.codePointAt(at));
          float x=part.x+paint.measureText(part.text,0,at)+ordinal*part.style.charSpacing;
          canvas.drawText(part.text,at,at+count,x,part.baseline,paint);at+=count;ordinal++;
        }
      } else canvas.drawText(part.text,part.x,part.baseline,paint);
    }
    int[] pixels = argbPixels;
    bitmap.getPixels(pixels,0,width,0,0,width,height);
    byte[] rgba=new byte[pixels.length*4];
    for(int i=0;i<pixels.length;i++) {
      int color=pixels[i];rgba[i*4]=(byte)(color>>16);rgba[i*4+1]=(byte)(color>>8);
      rgba[i*4+2]=(byte)color;rgba[i*4+3]=(byte)(color>>>24);
    }
    return rgba;
  }

  static byte[] readAll(InputStream in) throws IOException {
    ByteArrayOutputStream out = new ByteArrayOutputStream();
    byte[] buffer = new byte[65536];
    for (int n; (n = in.read(buffer)) > 0; ) out.write(buffer, 0, n);
    return out.toByteArray();
  }
}
