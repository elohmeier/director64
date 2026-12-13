// Text, rich-text, text-box chrome, selection, native buttons, and member
// image/text readback for the software compositor.
#include "compositor_internal.h"
#include "buttons.h"
#include <ctype.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static bool text_is_utf8(const char *text) {
  const unsigned char *s = (const unsigned char *)text;
  while (*s) {
    if (*s < 0x80) {
      s++;
      continue;
    }
    unsigned extra = (*s & 0xe0) == 0xc0 ? 1 : (*s & 0xf0) == 0xe0 ? 2
                   : (*s & 0xf8) == 0xf0 ? 3 : 0;
    if (!extra)
      return false;
    for (unsigned i = 1; i <= extra; i++)
      if ((s[i] & 0xc0) != 0x80)
        return false;
    s += extra + 1;
  }
  return true;
}
static uint32_t text_key(const char *text, int width, int height,
                         const wc_text_style_t *style) {
  uint32_t hash = 2166136261u;
  for (const unsigned char *p = (const unsigned char *)text; *p; p++)
    hash = (hash ^ *p) * 16777619u;
  hash = (hash ^ (uint32_t)width) * 16777619u;
  hash = (hash ^ (uint32_t)height) * 16777619u;
  if (style) {
    hash = (hash ^ style->font) * 16777619u;
    hash = (hash ^ style->size) * 16777619u;
    hash = (hash ^ style->align) * 16777619u;
    hash = (hash ^ (uint32_t)style->ascent) * 16777619u;
    hash = (hash ^ (uint32_t)style->line_height) * 16777619u;
    hash = (hash ^ style->face) * 16777619u;
  }
  return hash;
}
// Recovered text is UTF-8; legacy FileIO/key strings use Windows1252.
// Preserve its Euro/punctuation mappings rather than treating bytes80..9f as
// Latin1 controls when a selected CAR file contains those characters.
static const char *utf8_text(const char *text) {
  static char converted[8192];
  static const uint16_t western[32]={0x20ac,0x81,0x201a,0x192,0x201e,0x2026,0x2020,0x2021,
    0x2c6,0x2030,0x160,0x2039,0x152,0x8d,0x17d,0x8f,0x90,0x2018,0x2019,0x201c,
    0x201d,0x2022,0x2013,0x2014,0x2dc,0x2122,0x161,0x203a,0x153,0x9d,0x17e,0x178};
  if (text_is_utf8(text))return text;
  size_t at=0;
  for(const unsigned char *p=(const unsigned char *)text;*p && at+3<sizeof(converted);p++) {
    unsigned cp=*p>=0x80 && *p<0xa0?western[*p-0x80]:*p;
    if(cp<0x80)converted[at++]=(char)cp;
    else if(cp<0x800){converted[at++]=(char)(0xc0|cp>>6);converted[at++]=(char)(0x80|(cp&0x3f));}
    else {converted[at++]=(char)(0xe0|cp>>12);converted[at++]=(char)(0x80|(cp>>6&0x3f));converted[at++]=(char)(0x80|(cp&0x3f));}
  }
  converted[at]=0;return converted;
}
// Where the host set each character of a box (x, y, w, h per character).
enum { WC_LAYOUT_CHARS = 4096 };
static int16_t layout_boxes[WC_LAYOUT_CHARS * 4];
static int text_layout(wc_t *c, const char *text, int width, int height,
                       const wc_text_style_t *style) {
  if (!c->host.layout)
    return 0;
  int count = c->host.layout(c->host.ctx, text, width, height, style, layout_boxes,
                             WC_LAYOUT_CHARS);
  return count < 0 ? 0 : count;
}
bool wc_draw_text(wc_t *c, const char *text, const wc_text_style_t *style,
                      uint32_t color, unsigned alpha, int l, int t, int r, int b,
                      const wc_text_run_t *runs, unsigned run_count, int scroll) {
  int width = r - l, visible_height = b - t;
  if (scroll < 0) scroll = 0;
  if (scroll > 4096) return false;
  int height = visible_height + scroll;
  if (!text || !*text || width <= 0 || height <= 0) return true;
  if (!c->host.text || width > 4096 || height > 4096) return false;
  text = utf8_text(text);
  uint32_t key = text_key(text, width, height, style);
  for (unsigned i = 0; i < run_count; i++) key = (key ^ runs[i].offset) * 16777619u;
  key = (key ^ run_count) * 16777619u;
  wc_text_t *slot = NULL, *oldest = &c->texts[0];
  for (unsigned i = 0; i < WC_TEXT_SLOTS; i++) {
    wc_text_t *entry = &c->texts[i];
    if (entry->coverage && entry->key == key && entry->width == width &&
        entry->height == height) {
      slot = entry;
      break;
    }
    if (!entry->coverage || entry->last < oldest->last)
      oldest = entry;
  }
  if (!slot) {
    slot = oldest;
    if (slot->gpu_id && c->gpu.evict_texture)
      c->gpu.evict_texture(c->gpu.ctx, slot->gpu_id);
    free(slot->coverage);
    free(slot->runs);
    free(slot->rgba);slot->rgba=NULL;
    free(slot->gpu_rgba);slot->gpu_rgba=NULL;
    slot->gpu_id=0;
    slot->gpu_color=0;
    slot->runs = NULL;
    slot->coverage = calloc((size_t)width * height, 1);
    if (!slot->coverage || !c->host.text(c->host.ctx, text, width, height,
                                         style, slot->coverage)) {
      free(slot->coverage);
      slot->coverage = NULL;
      return false;
    }
    slot->key = key;
    slot->width = width;
    slot->height = height;
    // Colour runs: each character's box takes its run's colour.
    int count = run_count ? text_layout(c, text, width, height, style) : 0;
    if (count && (slot->runs = calloc((size_t)width * height, 1))) {
      unsigned run = 0;
      for (int i = 0; i < count; i++) {
        while (run + 1 < run_count && runs[run + 1].offset <= (uint32_t)i)
          run++;
        if (runs[run].offset > (uint32_t)i)
          continue;
        const int16_t *box = &layout_boxes[i * 4];
        for (int y = box[1] < 0 ? 0 : box[1]; y < box[1] + box[3] && y < height; y++)
          for (int x = box[0] < 0 ? 0 : box[0]; x < box[0] + box[2] && x < width; x++)
            slot->runs[y * width + x] = (uint8_t)(run + 1);
      }
    }
  }
  slot->last = c->serial;
  if (c->gpu_scene_open && !c->target && c->gpu.draw_bitmap) {
    int fdx = 0, fdy = 0, cl = l, ct = t, cr = r, cb = b;
    if (wc_film_separable_rect(c, l, t, r, b, &fdx, &fdy, &cl, &ct, &cr, &cb)) {
      if (cr <= cl || cb <= ct)
        return true;
      uint32_t color_sig = color & 0xffffffu;
      if (run_count) {
        uint32_t h = color_sig ^ 0x9e3779b9u;
        for (unsigned i = 0; i < run_count; i++)
          h = (h ^ runs[i].rgb) * 16777619u;
        color_sig = h | 0x01000000u;
      }
      if (!slot->gpu_rgba || slot->gpu_color != color_sig) {
        if (!slot->gpu_rgba)
          slot->gpu_rgba = malloc((size_t)width * (size_t)height * sizeof(uint32_t));
        if (slot->gpu_rgba) {
          if (slot->gpu_id && c->gpu.evict_texture)
            c->gpu.evict_texture(c->gpu.ctx, slot->gpu_id);
          slot->gpu_id = wc_alloc_gpu_id(c);
          slot->gpu_color = color_sig;
          size_t total = (size_t)width * (size_t)height;
          const uint8_t *cov = slot->coverage;
          const uint8_t *rp = slot->runs;
          for (size_t i = 0; i < total; i++) {
            unsigned cv = cov[i];
            if (!cv) {
              slot->gpu_rgba[i] = 0u;
            } else {
              unsigned run = rp ? rp[i] : 0u;
              uint32_t rgb = (run && run <= run_count) ? runs[run - 1].rgb : color;
              slot->gpu_rgba[i] = (rgb & 0xffffffu) | (cv << 24);
            }
          }
        }
      }
      if (slot->gpu_rgba) {
        wc_gpu_bitmap_t cmd = {
            .tex_id = slot->gpu_id,
            .pixels = slot->gpu_rgba,
            .width = (unsigned)width,
            .height = (unsigned)height,
            .stride = (unsigned)width,
            .source_width = (unsigned)width,
            .source_height = (unsigned)visible_height,
            .source_x = 0,
            .source_y = -scroll,
            .dst_l = l + fdx,
            .dst_t = t + fdy,
            .dst_r = r + fdx,
            .dst_b = b + fdy,
            .clip_l = cl,
            .clip_t = ct,
            .clip_r = cr,
            .clip_b = cb,
            .ink = 8,
            .opacity = alpha >= 255u ? 100u : (alpha * 100u + 127u) / 255u,
            .fore_rgb = 0u,
            .back_rgb = 0xffffffu,
        };
        wc_gpu_flush_cpu(c);
        if (c->gpu.draw_bitmap(c->gpu.ctx, &cmd))
          return true;
      }
      wc_gpu_prepare_cpu(c, cl, ct, cr, cb);
    }
  }
  if (c->film_transform_count) {
    int cl=l, ct=t, cr=r, cb=b;
    film_destination_bounds(c, &cl, &ct, &cr, &cb);
    wc_gpu_prepare_cpu(c, cl, ct, cr, cb);
    for (int y=ct; y<cb; y++) for (int x=cl; x<cr; x++) {
      float px,py;
      if (!dg_film_transform_point(c->film_transform,c->film_transform_count,
                                  x+0.5f,y+0.5f,&px,&py) ||
          px<l || py<t || px>=r || py>=b) continue;
      unsigned sx=(unsigned)(px-l), sy=(unsigned)(py-t)+scroll;
      unsigned coverage=slot->coverage[(size_t)sy*width+sx];
      unsigned run=slot->runs ? slot->runs[(size_t)sy*width+sx] : 0;
      if (coverage) blend(&target(c)[(size_t)y*c->width+(size_t)x],
          run && run<=run_count ? runs[run-1].rgb : color, coverage*alpha/255);
    }
    return true;
  }
  for (int y = 0; y < visible_height; y++) {
    if (t + y < c->clip_t || t + y >= c->clip_b)
      continue;
    for (int x = 0; x < width; x++) {
      if (l + x < c->clip_l || l + x >= c->clip_r)
        continue;
      unsigned coverage = slot->coverage[(y + scroll) * width + x];
      unsigned run = slot->runs ? slot->runs[(y + scroll) * width + x] : 0;
      if (coverage)
        blend(&target(c)[(size_t)(t + y) * c->width + (size_t)(l + x)],
              run && run <= run_count ? runs[run - 1].rgb : color, coverage * alpha / 255);
    }
  }
  return true;
}

static bool text_font_name(const char *a,const char *b) {
  size_t an=strlen(a),bn=strlen(b);
  while(an && (a[an-1]==' ' || a[an-1]=='*'))an--;
  while(bn && (b[bn-1]==' ' || b[bn-1]=='*'))bn--;
  if(an!=bn)return false;
  for(size_t i=0;i<an;i++)if(tolower((unsigned char)a[i])!=tolower((unsigned char)b[i]))return false;
  return true;
}
static const dg_text_style_t *text_font_style(dg_runtime_t *d,const char *name,unsigned size) {
  const dg_text_style_t *match=NULL;
  unsigned distance=UINT32_MAX;
  for(unsigned file=0;d && file<d->loaded_count;file++) {
    const dg_movie_t *movie=d->loaded[file];
    for(unsigned i=0;movie && i<movie->member_count;i++) {
      const dg_member_t *candidate=&movie->members[i];
      const dg_text_style_t *styles[]={candidate->text_style,candidate->text_insert_style};
      for(unsigned k=0;k<2;k++)if(styles[k] && styles[k]->font_id && styles[k]->font_name &&
          text_font_name(styles[k]->font_name,name)) {
        unsigned delta=styles[k]->size>size?styles[k]->size-size:size-styles[k]->size;
        if(delta<distance){match=styles[k];distance=delta;}
      }
    }
  }
  return match;
}
static const dg_text_style_t *fallback_font_style(dg_runtime_t *d, unsigned size) {
  const dg_text_style_t *match = text_font_style(d, "Arial", size);
  if (match) return match;
  unsigned distance = UINT32_MAX;
  for (unsigned file = 0; d && file < d->loaded_count; file++) {
    const dg_movie_t *movie = d->loaded[file];
    for (unsigned i = 0; movie && i < movie->member_count; i++) {
      const dg_member_t *candidate = &movie->members[i];
      const dg_text_style_t *styles[] = {candidate->text_style, candidate->text_insert_style};
      for (unsigned k = 0; k < 2; k++)
        if (styles[k] && styles[k]->font_id) {
          unsigned delta = styles[k]->size > size ? styles[k]->size - size : size - styles[k]->size;
          if (delta < distance) { match = styles[k]; distance = delta; }
        }
    }
  }
  return match;
}
// The style a text member sets in: its authored one, or NULL for the
// builtin monospace font.
const wc_text_style_t *wc_member_text_style(dg_runtime_t *d, const dg_member_t *m,
                                                wc_text_style_t *authored, int *scroll) {
  *scroll = 0;
  if (!d || !dg_p_modern(&d->profile)) return NULL;
  const dg_text_style_t *st = m->text_style;
  const char *font = NULL;
  unsigned size = 0, align = 0, face = m->text_format_count ? m->text_formats[0].face : 0;
  for (unsigned j = 0; j < d->field_count; j++)
    if (d->field_members[j] == m->id) {
      *scroll = d->field_scroll[j];
      font = d->field_font_changed[j] ? d->field_fonts[j] : NULL;
      size = d->field_size_changed[j]?(d->field_sizes[j]?d->field_sizes[j]:12):0;
      align = d->field_align[j];
      if(d->field_face_changed[j])face=d->field_faces[j];
      else if(d->field_text_changed[j] && m->text_format_count)face=m->text_formats[m->text_format_count-1].face;
      if (d->field_text_changed[j] && m->text_insert_style)
        st = m->text_insert_style;
      break;
    }
  if (st || font || size || align || face) {
    *authored = st ? (wc_text_style_t){st->font_id, st->size, st->align, st->ascent, st->line_height, face}
                   : (wc_text_style_t){0, 12, 0, 12, 15, face};
    if (size) {
      unsigned old = authored->size ? authored->size : 12;
      authored->ascent = (authored->ascent * size + old / 2) / old;
      authored->line_height = (authored->line_height * size + old / 2) / old;
      authored->size = size;
    }
    if (align) authored->align = align - 1;
    for(unsigned j=0;j<d->field_count;j++)if(d->field_members[j]==m->id&&d->field_line_space[j]>0)
      authored->line_height=d->field_line_space[j];
    if (font && *font) {
      const dg_text_style_t *match=text_font_style(d,font,authored->size);
      // Original8.5 retains an unavailable requested .font while rendering its
      // Windows Arial fallback. Use that recovered face, never an unrelated
      // member's previous font or the host browser's implicit fallback.
      if(!match && dg_p_d85(&d->profile)) {
        match=text_font_style(d,"Arial",authored->size);
        if(match && d->platform.trace) {
          char note[160];snprintf(note,sizeof(note),"TEXT_FONT_FALLBACK requested=%s rendered=Arial",font);
          d->platform.trace(d->context,note);
        }
      }
      if (!match || !match->font_id) {
        char message[160];snprintf(message,sizeof(message),"requested text font is absent from the recovered font inventory: %s",font);
        lv_fail(d->values,message);authored->font=0;
      } else {
        unsigned base=match->size?match->size:12;
        authored->font=match->font_id;
        authored->ascent=(match->ascent*(int)authored->size+(int)base/2)/(int)base;
        authored->line_height=(match->line_height*(int)authored->size+(int)base/2)/(int)base;
      }
    }
    if (!authored->font && !d->values->failed) {
      // Unembedded system fonts (e.g. Comic Sans MS in Loewenzahn Advent) carry
      // font_id 0; resolve them to the movie's recovered Arial/embedded face
      // rather than passing invalid font id 0 to the host rasterizer.
      const dg_text_style_t *fb = fallback_font_style(d, authored->size);
      if (fb && fb->font_id) {
        authored->font = fb->font_id;
        if (st && st->font_name && d->platform.trace) {
          char note[160];
          snprintf(note, sizeof(note), "TEXT_FONT_FALLBACK requested=%s rendered=%s",
                   st->font_name, fb->font_name ? fb->font_name : "embedded");
          d->platform.trace(d->context, note);
        }
      } else {
        return NULL;
      }
    }
    return authored;
  }
  return NULL;
}
// Whole-field style mutations retain the other initial character styles.
// Replacing the text adopts its insertion style and no longer uses the old
// character ranges. Hosts receive the same normalized styles for images,
// stage rendering and character geometry.
static const dg_text_format_t *member_text_formats_base(dg_runtime_t *d,const dg_member_t *m,
                          const char *text,const wc_text_style_t *base,unsigned *count) {
  const dg_text_format_t *live=dg_text_formats(d,m->id,count);if(live)return live;
  *count=m->text_format_count;
  static dg_text_format_t changed[4096];
  if(!m->text_formats || !m->text_format_count || m->text_format_count>4096 ||
      !m->text || !text || strcmp(m->text,text))return NULL;
  for(unsigned j=0;j<d->field_count;j++)if(d->field_members[j]==m->id) {
    if(d->field_text_changed[j])return NULL;
    lv_t color=d->values->roots[DG_FIELD_COLOR_ROOT+j];
    if(!d->field_font_changed[j] && !d->field_size_changed[j] && !d->field_align[j] &&
        !d->field_face_changed[j] && lv_type(color)==LV_VOID)return m->text_formats;
    memcpy(changed,m->text_formats,m->text_format_count*sizeof(*changed));
    for(unsigned i=0;i<m->text_format_count;i++) {
      dg_text_format_t *f=&changed[i];unsigned old=f->size?f->size:12;
      if(d->field_size_changed[j]) {
        f->size=d->field_sizes[j];unsigned effective=f->size?f->size:12;
        f->ascent=(int16_t)((f->ascent*(int)effective+(int)old/2)/(int)old);
        f->line_height=(int16_t)((f->line_height*(int)effective+(int)old/2)/(int)old);
      }
      if(d->field_font_changed[j] && base) {
        unsigned n=base->size?base->size:12;f->font=(uint8_t)base->font;
        unsigned effective=f->size?f->size:12;
        f->ascent=(int16_t)((base->ascent*(int)effective+(int)n/2)/(int)n);
        f->line_height=(int16_t)((base->line_height*(int)effective+(int)n/2)/(int)n);
      }
      if(d->field_align[j])f->align=d->field_align[j]-1;
      if(d->field_face_changed[j])f->face=d->field_faces[j];
      if(lv_type(color)!=LV_VOID) {
        unsigned n=(unsigned)lv_integer(d->values,color);
        f->rgb=lv_type(color)==LV_COLOR || n>255?n:dg_stage_palette(d)[n];
      }
    }
    return changed;
  }
  return m->text_formats;
}
const dg_text_format_t *wc_member_text_formats(dg_runtime_t *d,const dg_member_t *m,
                          const char *text,const wc_text_style_t *base,unsigned *count) {
  const dg_text_format_t *formats=member_text_formats_base(d,m,text,base,count);
  unsigned flags=0;
  if (dg_p_cap_text_box(&d->profile)) {
    dg_text_box_settings_t box;
    flags=m->text_box_present?DG_TEXT_CLASSIC_FIELD:0;
    if(dg_text_box_settings(d,m->id,&box) && !box.wrap)flags|=DG_TEXT_NO_WRAP;
    if(flags && !formats && base && base->font) {
      static dg_text_format_t single;
      const dg_text_style_t *source=m->text_insert_style?m->text_insert_style:m->text_style;
      uint32_t rgb=source?source->color:0;
      for(unsigned i=0;i<d->field_count;i++)if(d->field_members[i]==m->id) {
        lv_t color=d->values->roots[DG_FIELD_COLOR_ROOT+i];
        if(lv_type(color)!=LV_VOID) {
          unsigned n=(unsigned)lv_integer(d->values,color);const uint32_t *palette=dg_stage_palette(d);
          rgb=lv_type(color)==LV_COLOR||n>255||!palette?n:palette[n];
        }
        break;
      }
      single=(dg_text_format_t){.font=(uint8_t)base->font,.size=(uint8_t)base->size,
        .align=(uint8_t)base->align,.face=(uint8_t)base->face,.ascent=(int16_t)base->ascent,
        .line_height=(int16_t)base->line_height,.rgb=rgb};
      formats=&single;*count=1;
    }
  }
  if(!formats || !*count || *count>4096)return formats;
  bool need_font=false;
  for(unsigned i=0;i<*count;i++)
    if(!formats[i].font){need_font=true;break;}
  if(!flags && !need_font)return formats;
  static dg_text_format_t adjusted[4096];
  memcpy(adjusted,formats,*count*sizeof(*adjusted));
  for(unsigned i=0;i<*count;i++) {
    if(flags)adjusted[i].layout_flags|=(uint16_t)flags;
    if(!adjusted[i].font) {
      const dg_text_style_t *fb=fallback_font_style(d,adjusted[i].size?adjusted[i].size:12);
      if(!fb || !fb->font_id){*count=0;return NULL;}
      adjusted[i].font=fb->font_id;
    }
  }
  return adjusted;
}
static int member_layout(wc_t *c,dg_runtime_t *d,const dg_member_t *m,const char *text,
                         int width,int height,const wc_text_style_t *style) {
  unsigned format_count=0;const dg_text_format_t *formats=wc_member_text_formats(d,m,text,style,&format_count);
  if(!formats)return text_layout(c,utf8_text(text),width,height,style);
  if(!c->host.rich_layout){lv_fail(d->values,"formatted text layout service unavailable");return 0;}
  int n=c->host.rich_layout(c->host.ctx,utf8_text(text),width,height,formats,format_count,
                           layout_boxes,WC_LAYOUT_CHARS);
  return n<0?0:n>WC_LAYOUT_CHARS?WC_LAYOUT_CHARS:n;
}
static void text_box_plane(wc_t *c, int l, int t, int r, int b, uint32_t rgb,
                           unsigned alpha) {
  int cl = l, ct = t, cr = r, cb = b;
  film_destination_bounds(c, &cl, &ct, &cr, &cb);
  if (cr <= cl || cb <= ct)
    return;
  if (c->gpu_scene_open && !c->target) {
    int fdx = 0, fdy = 0, gcl = cl, gct = ct, gcr = cr, gcb = cb;
    if (wc_film_separable_rect(c, l, t, r, b, &fdx, &fdy, &gcl, &gct, &gcr, &gcb)) {
      if (gcr <= gcl || gcb <= gct)
        return;
      if (alpha >= 255u && c->gpu.clear_rect) {
        wc_gpu_flush_cpu(c);
        c->gpu.clear_rect(c->gpu.ctx, gcl, gct, gcr, gcb, (rgb & 0xffffffu) | 0xff000000u);
        return;
      }
      if (alpha > 0u && c->gpu.draw_bitmap) {
        uint32_t solid = (rgb & 0xffffffu) | ((alpha & 255u) << 24);
        wc_gpu_bitmap_t cmd = {
            .tex_id = 0, .pixels = &solid, .width = 1, .height = 1, .stride = 1,
            .source_width = 1, .source_height = 1,
            .dst_l = gcl, .dst_t = gct, .dst_r = gcr, .dst_b = gcb,
            .clip_l = gcl, .clip_t = gct, .clip_r = gcr, .clip_b = gcb,
            .ink = 8, .opacity = 100, .fore_rgb = 0u, .back_rgb = 0xffffffu,
        };
        wc_gpu_flush_cpu(c);
        if (c->gpu.draw_bitmap(c->gpu.ctx, &cmd))
          return;
      }
    }
    wc_gpu_prepare_cpu(c, cl, ct, cr, cb);
  }
  for (int y = ct; y < cb; y++)
    for (int x = cl; x < cr; x++) {
      float px = x + 0.5f, py = y + 0.5f;
      if (c->film_transform_count &&
          !dg_film_transform_point(c->film_transform, c->film_transform_count,
                                   px, py, &px, &py))
        continue;
      if (px >= l && px < r && py >= t && py < b)
        blend(&target(c)[(size_t)y * c->width + (size_t)x], rgb, alpha);
    }
}
void wc_draw_text_box(wc_t *c, dg_runtime_t *d, const dg_member_t *m,
                          unsigned ink, unsigned alpha, int l, int t, int r,
                          int b) {
  dg_text_box_settings_t box;
  if (!dg_text_box_settings(d, m->id, &box) || !box.present)
    return;
  // The original field's rect/pageHeight measure its text area, independent
  // of chrome. Horizontal gutters surround it; vertical gutter is shared
  // above/below. The border and positive shadow lie outside that area.
  int gl = (int)box.margin, gt = (int)box.margin / 2, gb = (int)box.margin - gt,
      n = (int)box.border, s = (int)box.shadow;
  int left = l - gl - n, top = t - gt - n, right = r + gl + n,
      bottom = b + gb + n;
  if (s)
    text_box_plane(c, left + s, top + s, right + s, bottom + s, 0, alpha);
  if (ink == 0 || ink == 32 || box.bg_rgb != 0xffffff)
    text_box_plane(c, left, top, right, bottom,
                   opaque_rgb(box.bg_rgb) & 0xffffff, alpha);
  if (n) {
    text_box_plane(c, left, top, right, top + n, 0, alpha);
    text_box_plane(c, left, bottom - n, right, bottom, 0, alpha);
    text_box_plane(c, left, top + n, left + n, bottom - n, 0, alpha);
    text_box_plane(c, right - n, top + n, right, bottom - n, 0, alpha);
  }
}
bool wc_draw_formatted_text(wc_t *c, const char *text,
                                const dg_text_format_t *formats, unsigned count,
                                unsigned alpha, int l, int t, int r, int b,
                                int scroll) {
  int width=r-l,visible=b-t;if(scroll<0)scroll=0;
  if(!text || !*text || width<=0 || visible<=0)return true;
  if(!c->host.rich_text || width>4096 || visible>4096-scroll)return false;
  int height=visible+scroll;const char *utf8=utf8_text(text);
  uint32_t key=text_key(utf8,width,height,NULL)^0x52494348u;
  for(unsigned i=0;i<count;i++) {
    const dg_text_format_t *f=&formats[i];
    const uint32_t parts[]={f->offset,f->rgb,f->font,f->size,f->face,f->align,(uint16_t)f->ascent,(uint16_t)f->line_height,(uint16_t)f->char_spacing,f->layout_flags};
    for(unsigned k=0;k<10;k++)key=(key^parts[k])*16777619u;
  }
  wc_text_t *slot=NULL,*oldest=&c->texts[0];
  for(unsigned i=0;i<WC_TEXT_SLOTS;i++) {
    wc_text_t *e=&c->texts[i];if(e->rgba && e->key==key && e->width==width && e->height==height){slot=e;break;}
    if((!e->coverage&&!e->rgba) || e->last<oldest->last)oldest=e;
  }
  if(!slot) {
    slot=oldest;
    if (slot->gpu_id && c->gpu.evict_texture)
      c->gpu.evict_texture(c->gpu.ctx, slot->gpu_id);
    free(slot->coverage);free(slot->runs);free(slot->rgba);free(slot->gpu_rgba);
    slot->coverage=NULL;slot->runs=NULL;slot->gpu_rgba=NULL;slot->gpu_id=0;slot->gpu_color=0;
    slot->rgba=calloc((size_t)width*height,sizeof(*slot->rgba));
    if(!slot->rgba || !c->host.rich_text(c->host.ctx,utf8,width,height,formats,count,slot->rgba)) {
      free(slot->rgba);slot->rgba=NULL;return false;
    }
    slot->key=key;slot->width=width;slot->height=height;
  }
  slot->last=c->serial;
  int cl=l,ct=t,cr=r,cb=b;
  film_destination_bounds(c,&cl,&ct,&cr,&cb);
  if (cr <= cl || cb <= ct) return true;
  if (c->gpu_scene_open && !c->target && c->gpu.draw_bitmap) {
    int fdx = 0, fdy = 0, gcl = cl, gct = ct, gcr = cr, gcb = cb;
    if (wc_film_separable_rect(c, l, t, r, b, &fdx, &fdy, &gcl, &gct, &gcr, &gcb)) {
      if (gcr <= gcl || gcb <= gct)
        return true;
      if (!slot->gpu_id) slot->gpu_id = wc_alloc_gpu_id(c);
      wc_gpu_bitmap_t cmd = {
          .tex_id = slot->gpu_id, .pixels = slot->rgba,
          .width = (unsigned)width, .height = (unsigned)height, .stride = (unsigned)width,
          .source_width = (unsigned)width, .source_height = (unsigned)visible,
          .source_x = 0, .source_y = -scroll,
          .dst_l = l + fdx, .dst_t = t + fdy, .dst_r = r + fdx, .dst_b = b + fdy,
          .clip_l = gcl, .clip_t = gct, .clip_r = gcr, .clip_b = gcb,
          .ink = 8, .opacity = alpha >= 255u ? 100u : (alpha * 100u + 127u) / 255u,
          .fore_rgb = 0u, .back_rgb = 0xffffffu,
      };
      wc_gpu_flush_cpu(c);
      if (c->gpu.draw_bitmap(c->gpu.ctx, &cmd))
        return true;
    }
    wc_gpu_prepare_cpu(c, cl, ct, cr, cb);
  } else if (c->gpu_scene_open && !c->target) {
    wc_gpu_prepare_cpu(c, cl, ct, cr, cb);
  }
  for(int y=ct;y<cb;y++)for(int x=cl;x<cr;x++) {
    float px=x+0.5f,py=y+0.5f;
    if(c->film_transform_count && !dg_film_transform_point(c->film_transform,c->film_transform_count,px,py,&px,&py))continue;
    if(px<l||px>=r||py<t||py>=b)continue;
    uint32_t p=slot->rgba[(size_t)((int)(py-t)+scroll)*width+(int)(px-l)];
    if(p>>24)blend(&target(c)[(size_t)y*c->width+(size_t)x],p&0xffffffu,(p>>24)*alpha/255);
  }
  return true;
}
static void selection_plane(wc_t *c,int l,int t,int r,int b,unsigned alpha) {
  int cl=l,ct=t,cr=r,cb=b;
  film_destination_bounds(c,&cl,&ct,&cr,&cb);
  wc_gpu_prepare_cpu(c, cl, ct, cr, cb);
  for(int y=ct;y<cb;y++)for(int x=cl;x<cr;x++) {
    float px=x+.5f,py=y+.5f;
    if(c->film_transform_count&&!dg_film_transform_point(c->film_transform,c->film_transform_count,px,py,&px,&py))continue;
    if(px>=l&&px<r&&py>=t&&py<b) {
      uint32_t *pixel=&target(c)[(size_t)y*c->width+(size_t)x];
      blend(pixel,(*pixel^0xffffffu)&0xffffffu,alpha);
    }
  }
}
void wc_draw_text_selection(wc_t *c,dg_runtime_t *d,const dg_member_t *m,
 const char *text,const wc_text_style_t *style,int scroll,unsigned alpha,int l,int t,int r,int b) {
  if(d->hilite_member!=m->id||d->hilite_start>=d->hilite_end||!text||r<=l||b<=t)return;
  if(scroll<0)scroll=0;
  if(scroll>4096||b-t>4096-scroll)return;
  int count=member_layout(c,d,m,text,r-l,b-t+scroll,style);
  unsigned end=d->hilite_end<(unsigned)count?d->hilite_end:(unsigned)count;
  struct {int l,t,r,b;} rows[WC_LAYOUT_CHARS];unsigned used=0;
  for(unsigned i=d->hilite_start;i<end;i++) {
    const int16_t *box=&layout_boxes[i*4];if(box[3]<=0)continue;
    int left=box[0],right=box[0]+box[2];
    if(right<left){int swap=left;left=right;right=swap;}
    if(right==left)right++;
    if(used&&rows[used-1].t==box[1]) {
      if(left<rows[used-1].l)rows[used-1].l=left;
      if(right>rows[used-1].r)rows[used-1].r=right;
      if(box[1]+box[3]>rows[used-1].b)rows[used-1].b=box[1]+box[3];
    } else {rows[used].l=left;rows[used].t=box[1];rows[used].r=right;rows[used++].b=box[1]+box[3];}
  }
  // A selected paragraph separator extends that row through the field's
  // right edge, as the authored dropdown's line range requests.
  unsigned unit=0;
  for(const unsigned char *p=(const unsigned char *)utf8_text(text);*p&&unit<end;) {
    unsigned char lead=*p++;unsigned units=lead>=0xf0?2:1;
    if((lead=='\r'||lead=='\n')&&unit>=d->hilite_start&&unit>0) {
      int previous=(int)unit-1;while(previous>=0&&layout_boxes[previous*4+3]<=0)previous--;
      if(previous>=0)for(unsigned j=0;j<used;j++)if(rows[j].t==layout_boxes[previous*4+1])rows[j].r=r-l;
    }
    while((*p&0xc0)==0x80)p++;
    unit+=units;
  }
  for(unsigned i=0;i<used;i++) {
    int left=l+rows[i].l,top=t+rows[i].t-scroll,right=l+rows[i].r,bottom=t+rows[i].b-scroll;
    if(left<l)left=l;
    if(top<t)top=t;
    if(right>r)right=r;
    if(bottom>b)bottom=b;
    if(right>left&&bottom>top)selection_plane(c,left,top,right,bottom,alpha);
  }
}
// Portable native controls. Their geometry and state are source/runtime data;
// these pixels do not claim parity with a particular Windows theme.
void wc_draw_native_button(wc_t *c,dg_runtime_t *d,const dg_member_t *m,
 unsigned alpha,int l,int t,int r,int b) {
  unsigned kind=dg_button_kind(m);bool selected=dg_button_hilite(d,m->id);
  int width=r-l,height=b-t;if(width<=0||height<=0)return;
  int side=height<13?height:13,mark_top=(height-side)/2;
  int cl=l,ct=t,cr=r,cb=b;
  film_destination_bounds(c,&cl,&ct,&cr,&cb);
  for(int y=ct;y<cb;y++)for(int x=cl;x<cr;x++) {
    float px=x+.5f,py=y+.5f;
    if(c->film_transform_count&&!dg_film_transform_point(c->film_transform,c->film_transform_count,px,py,&px,&py))continue;
    if(px<l||px>=r||py<t||py>=b)continue;
    int u=(int)(px-l),v=(int)(py-t);uint32_t color=0;bool paint=true;
    if(kind==DG_BUTTON_PUSH) {
      color=selected?0xa0a0a0:0xc0c0c0;
      if(!u||!v||u==width-1||v==height-1)color=0;
      else if(u==1||v==1)color=selected?0x606060:0xffffff;
      else if(u==width-2||v==height-2)color=selected?0xffffff:0x606060;
    } else if(u>=side||v<mark_top||v>=mark_top+side)paint=false;
    else {
      v-=mark_top;color=0xffffff;
      if(kind==DG_BUTTON_CHECK) {
        if(!u||!v||u==side-1||v==side-1)color=0;
        else if(selected) {
          int a=u*13/side,z=v*13/side;
          if((a>=2&&a<=5&&abs(z-(a+3))<=1)||(a>=5&&a<=10&&abs(z-(13-a))<=1))color=0;
        }
      } else {
        float center=side*.5f,dx=u+.5f-center,dy=v+.5f-center;
        float distance=dx*dx+dy*dy,radius=side*.5f;
        if(distance>radius*radius)paint=false;
        else if(distance>=(radius-1)*(radius-1)||
                (selected&&distance<=radius*radius*.20f))color=0;
      }
    }
    if(paint)blend(&target(c)[(size_t)y*c->width+(size_t)x],color,alpha);
  }
  const char *text=m->text;uint32_t label_color=m->text_style?m->text_style->color:0;
  for(unsigned i=0;i<d->field_count;i++)if(d->field_members[i]==m->id) {
    text=lv_cstr(d->values,d->values->roots[DG_FIELD_TEXT_ROOT+i]);
    lv_t color=d->values->roots[DG_FIELD_COLOR_ROOT+i];
    if(lv_type(color)!=LV_VOID) {
      unsigned n=(unsigned)lv_integer(d->values,color);const uint32_t *palette=dg_stage_palette(d);
      label_color=lv_type(color)==LV_COLOR||n>255||!palette?n:palette[n];
    }
  }
  if(!text||!*text)return;
  wc_text_style_t authored;int scroll;
  const wc_text_style_t *style=wc_member_text_style(d,m,&authored,&scroll);
  if(d->values->failed)return;
  int left=kind==DG_BUTTON_PUSH?l+2:l+side+4;
  int pitch=style&&style->line_height>0?style->line_height:13;
  int top=t+(height>pitch?(height-pitch)/2:0),right=r-(kind==DG_BUTTON_PUSH?2:0);
  if(style){authored=*style;authored.align=kind==DG_BUTTON_PUSH?1:0;style=&authored;}
  if(kind==DG_BUTTON_PUSH&&selected){left++;top++;right++;}
  if(right>left&&!wc_draw_text(c,text,style,label_color,alpha,left,top,right,b,NULL,0,0))
    lv_fail(d->values,"native button label rasterization failed");
}
const dg_text_extra_t *wc_member_color_runs(dg_runtime_t *d, const dg_member_t *m,
                                                const char *text) {
  if (!m->text || strcmp(text, m->text)) return NULL;
  for (unsigned j = 0; j < d->field_count; j++)
    if (d->field_members[j] == m->id && (d->field_text_changed[j] ||
        lv_type(d->values->roots[DG_FIELD_COLOR_ROOT + j]) != LV_VOID)) return NULL;
  return dg_text_extra(d, m->id);
}
// The character at (x, y) of a text member set in a width x height box, as
// the host laid it out: 0-based in Unicode characters, -1 for none.
int wc_text_char_at(wc_t *c, dg_runtime_t *d, const dg_member_t *m, const char *text, int width, int height,
                    int x, int y) {
  if (!m || !text || !*text || width <= 0 || height <= 0)
    return -1;
  wc_text_style_t authored;
  int scroll;
  const wc_text_style_t *style = wc_member_text_style(d, m, &authored, &scroll);
  text = utf8_text(text);
  if (scroll < 0) scroll = 0;
  if (scroll > 4096 || height > 4096 - scroll) return -1;
  y += scroll;
  int count = dg_p_modern(&d->profile)
      ? member_layout(c,d,m,text,width,height+scroll,style)
      : text_layout(c,text,width,height+scroll,style);
  for (int i = 0; i < count; i++) {
    const int16_t *box = &layout_boxes[i * 4];
    int left=box[0],right=box[0]+box[2];
    if(right<left){int swap=left;left=right;right=swap;}
    if(right==left)right++;
    if (x >= left && x < right && y >= box[1] && y < box[1] + box[3])
      return i;
  }
  return -1;
}
bool wc_text_position(wc_t *c,dg_runtime_t *d,const dg_member_t *m,const char *text,
                        int width,int position,int *x,int *y) {
  if(!m || !text || width<1 || width>4096 || !c->host.layout)return false;
  wc_text_style_t authored;int scroll;
  const wc_text_style_t *style=wc_member_text_style(d,m,&authored,&scroll);
  if(d->values->failed)return false;
  const char *utf8=utf8_text(text);
  int count = dg_p_modern(&d->profile)
      ? member_layout(c,d,m,text,width,4096,style)
      : text_layout(c,utf8,width,4096,style);
  if(*utf8 && !count)return false;
  int index=position>0?position-1:0;
  if(index<count && layout_boxes[index*4+3]>0) {
    *x=layout_boxes[index*4];*y=layout_boxes[index*4+1]+layout_boxes[index*4+3]-1;return true;
  }
  // A caret at/past the final character remains at its final line end.
  // Newline records have no glyph box, so find the preceding visible cell.
  int previous=index<count?index-1:count-1;
  for(;previous>=0;previous--)if(layout_boxes[previous*4+3]>0) {
    *x=layout_boxes[previous*4]+layout_boxes[previous*4+2];*y=layout_boxes[previous*4+1]+layout_boxes[previous*4+3]-1;return true;
  }
  *x=style && style->align==1?width/2:style && style->align==2?width:0;
  *y=style && style->line_height>0?style->line_height-1:12;return true;
}
int wc_text_height(wc_t *c,dg_runtime_t *d,const dg_member_t *m,const char *text,int width) {
  if(!m || !text || width<0 || width>4096 || !c->host.layout)return -1;
  wc_text_style_t authored;int scroll;
  const wc_text_style_t *style=wc_member_text_style(d,m,&authored,&scroll);
  if(d->values->failed)return -1;
  int line=style && style->line_height>0?style->line_height:13;
  if(!width || m->text_box_present) {
    int16_t probe[8]={0};int n=0;
    unsigned count=0;const dg_text_format_t *formats=wc_member_text_formats(d,m,text,style,&count);
    if(formats&&count&&c->host.rich_layout) {
      dg_text_format_t first=formats[0];first.offset=0;
      n=c->host.rich_layout(c->host.ctx,"\nX",4096,4096,&first,1,probe,2);
    } else if(c->host.layout) {
      n=c->host.layout(c->host.ctx,"\nX",4096,4096,style,probe,2);
    }
    if(n==2&&probe[5]>0)line=probe[5];
    if(!width)return line>0&&line<=4096?line:-1;
  }
  const char *utf8=utf8_text(text);
  int count=member_layout(c,d,m,text,width,4096,style),height=line;
  for(int i=0;i<count;i++) {
    const int16_t *box=&layout_boxes[i*4];
    int bottom=box[1]+(m->text_box_present?line:box[3]);
    if(bottom>height)height=bottom;
  }
  size_t end=strlen(utf8);
  while(end && (utf8[end-1]=='\r' || utf8[end-1]=='\n')) {
    char last=utf8[--end];
    if(last=='\n' && end && utf8[end-1]=='\r')end--;
    height+=line;
  }
  return height<=4096?height:-1;
}
bool wc_read_image(wc_t *c, dg_runtime_t *d, uint32_t member, dg_pixel_image_t *out) {
  memset(out, 0, sizeof(*out));
  const dg_member_t *m = member ? dg_member(d, member) : NULL;
  unsigned width = m ? m->width : 800, height = m ? m->height : 600;
  if(m && dg_p_cap_text_box(&d->profile))dg_text_dimensions(d,m->id,false,&width,&height);
  if ((member && !m) || !width || !height || width > 4096 || height > 4096)
    return false;
  uint32_t *pixels = malloc((size_t)width * height * sizeof(*pixels));
  if (!pixels) return false;
  *out = (dg_pixel_image_t){.width = width, .height = height, .depth = 32,
      .pixels = pixels, .use_alpha = true};
  if (!member) {
    wc_render(c, d, 0, 0, false, c->externals);
    for (unsigned y = 0; y < height; y++)
      for (unsigned x = 0; x < width; x++)
        pixels[(size_t)y * width + x] = c->scene[
            (size_t)(y * c->height / height) * c->width + x * c->width / width];
    return !d->values->failed;
  }
  if (m->type == 1 || m->type == 5 || m->type == 12) {
    unsigned sw, sh;
    sw = m->width; sh = m->height;
    const wc_image_t *image = wc_image(c, d->values, m->asset, sw, sh, 8);
    if (image) {
      for (unsigned y = 0; y < height; y++)
        for (unsigned x = 0; x < width; x++)
          pixels[(size_t)y * width + x] = image->pixels[
              (size_t)(y * image->height / height) * image->width + x * image->width / width];
      out->depth = image->depth ? image->depth : 32;
      return true;
    }
  } else if (m->type == 3 || m->type == 7) {
    uint8_t *coverage = calloc((size_t)width * height, 1);
    const char *text = m->text;
    for (unsigned j = 0; j < d->field_count; j++)
      if (d->field_members[j] == member)
        text = lv_cstr(d->values, d->values->roots[DG_FIELD_TEXT_ROOT + j]);
    wc_text_style_t authored;
    int scroll;
    const wc_text_style_t *style = wc_member_text_style(d, m, &authored, &scroll);
    if (dg_p_modern(&d->profile)) {
      unsigned format_count=0;const dg_text_format_t *formats=wc_member_text_formats(d,m,text,style,&format_count);
      if(formats) {
        bool rich_ok=c->host.rich_text && c->host.rich_text(c->host.ctx,utf8_text(text),width,height,
            formats,format_count,pixels);
        free(coverage);if(rich_ok)return true;
        free(pixels);memset(out,0,sizeof(*out));
        lv_fail(d->values,"formatted text rasterization service unavailable or failed");return false;
      }
    }
    bool ok = !d->values->failed && coverage && c->host.text && text &&
        c->host.text(c->host.ctx, utf8_text(text), (int)width, (int)height, style, coverage);
    if (ok) {
      uint32_t rgb = m->text_style ? m->text_style->color : 0;
      for (unsigned j = 0; j < d->field_count; j++)
        if (d->field_members[j] == member) {
          if (d->field_text_changed[j] && m->text_insert_style) rgb = m->text_insert_style->color;
          lv_t value = d->values->roots[DG_FIELD_COLOR_ROOT + j];
          if (lv_type(value) != LV_VOID) {
            unsigned n = (unsigned)lv_integer(d->values, value);
            rgb = lv_type(value) == LV_COLOR || n > 255 ? n : dg_stage_palette(d)[n];
          }
        }
      uint32_t color = opaque_rgb(rgb) & 0xffffffu;
      for (size_t i = 0; i < (size_t)width * height; i++)
        pixels[i] = coverage[i] ? color | (uint32_t)coverage[i] << 24 : 0x00ffffffu;
      if (dg_p_d85(&d->profile)) {
        const dg_text_extra_t *extra = wc_member_color_runs(d, m, text);
        if (extra && extra->run_count) {
          int count = text_layout(c, utf8_text(text), width, height, style);
          unsigned run = 0;
          for (int i = 0; i < count; i++) {
            while (run + 1 < extra->run_count && extra->runs[run + 1].offset <= (unsigned)i) run++;
            if (extra->runs[run].offset > (unsigned)i) continue;
            uint32_t run_rgb = opaque_rgb(extra->runs[run].rgb) & 0xffffffu;
            const int16_t *box = &layout_boxes[i * 4];
            for (int y = box[1] < 0 ? 0 : box[1]; y < box[1] + box[3] && y < (int)height; y++)
              for (int x = box[0] < 0 ? 0 : box[0]; x < box[0] + box[2] && x < (int)width; x++) {
                size_t p = (size_t)y * width + x;
                if (coverage[p]) pixels[p] = run_rgb | (uint32_t)coverage[p] << 24;
              }
          }
        }
      }
    }
    free(coverage);
    if (ok) return true;
  }
  free(pixels);
  memset(out, 0, sizeof(*out));
  return false;
}

