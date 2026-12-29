// Windows compact presenter for MimoTrip's opaque Blood scenes.
// Compiled inside the pinned Blood 0.0.26 Win32 renderer after scene preparation.
// Original shaders and host code copyright (c) 2026 Anomaly, MIT (see LICENSE).
// Glyph shaping, DPI snapping, clipping indices, paint order, overlays, and
// ClearType classification all come from Blood. No secondary scene graph.
typedef struct {
    UiGpu *g;
    uint32_t *pixels;
    int width, height, y0, y1;
    float sx, sy, aa;
    uint32_t clip_n;
} MtRaster;

static float mt_linear[256];
static uint8_t mt_srgb[65536];
static float mt_slope[16385];
static INIT_ONCE mt_tables = INIT_ONCE_STATIC_INIT;
static BOOL CALLBACK mt_init_tables(PINIT_ONCE once, void *arg, void **ctx) {
    (void)once; (void)arg; (void)ctx;
    for (int i=0;i<256;++i) mt_linear[i]=ui_win_srgb_to_lin((uint8_t)i);
    for (int i=0;i<65536;++i) {
        float v=(float)i/65535.f;
        v=v<=.0031308f ? 12.92f*v : 1.055f*powf(v,1.f/2.4f)-.055f;
        mt_srgb[i]=(uint8_t)(v*255.f+.5f);
    }
    // Clamp the dither derivative at .25, where it has already reached one.
    // 16-bit linear sampling keeps the dither below one sRGB code point.
    for (int i=0; i<=16384; ++i) {
        float v=fmaxf(.0031308f,(float)i/65536.f);
        mt_slope[i]=fminf(1.f,fmaxf(1.f/12.92f,2.27488f*powf(v,7.f/12.f)));
    }
    return TRUE;
}
static inline uint32_t mt_encode(float x) {
    return mt_srgb[(uint32_t)(fminf(1.f,fmaxf(0.f,x))*65535.f+.5f)];
}
static inline uint32_t mt_pack(float red,float green,float blue) {
    return 0xff000000u | (mt_encode(red)<<16) | (mt_encode(green)<<8) | mt_encode(blue);
}
static inline void mt_blend(uint32_t *dst,float red,float green,float blue,float alpha) {
    if (alpha <= 0.f) return;
    if (alpha < 1.f) {
        uint32_t old=*dst;
        float inv=1.f-alpha;
        red+=mt_linear[(old>>16)&255]*inv;
        green+=mt_linear[(old>>8)&255]*inv;
        blue+=mt_linear[old&255]*inv;
    }
    *dst=mt_pack(red,green,blue);
}
static inline float mt_clip(MtRaster *r,uint32_t index,float x,float y) {
    if(index>=r->clip_n) return 1.f;
    const ClipRect *cr=&r->g->clips[index];
    float left=x-cr->rect[0], top=y-cr->rect[1];
    float right=cr->rect[2]-left, bottom=cr->rect[3]-top;
    if(cr->rect[2]<=0 || cr->rect[3]<=0)
        return (cr->rect[0]==0 && cr->rect[1]==0 && cr->rect[2]==0 && cr->rect[3]==0)?1.f:0.f;
    if(left<0 || top<0 || right<0 || bottom<0) return 0.f;
    float rad=fmaxf(fmaxf(cr->radii[0],cr->radii[1]),fmaxf(cr->radii[2],cr->radii[3]));
    if(rad<=.01f) return 1.f;
    float d=fminf(fminf(left,right),fminf(top,bottom));
    if(d>=rad+r->aa) return 1.f;
    float dx[4]={left,right,right,left},dy[4]={top,top,bottom,bottom};
    for(int k=0;k<4;k++){
        float radius=cr->radii[k];
        if(dx[k]<radius && dy[k]<radius){
            float ax=radius-dx[k], ay=radius-dy[k];
            d=fminf(d,radius-sqrtf(ax*ax+ay*ay));
        }
    }
    return fmaxf(0.f,fminf(1.f,.5f+d/fminf(1.f,r->aa)));
}
#include "shapes.h"
#include "detail.h"

typedef struct {
    MtRaster raster;
    const StrokeInst *strokes;
    volatile LONG next;
    uint32_t clear;
} MtFrame;

static void mt_run_glyphs(MtRaster *r,uint32_t first,uint32_t count,bool text) {
    UiGpu *g=r->g;
    for (uint32_t i=first;i<first+count;i++)
        mt_glyph(r,&g->glyphs[i],text && g->last_frame.ct_ready && glyph_ct_get(g->glyph_ct_bits,i),
                 g->last_frame.ct_params);
}
static void mt_layer(MtRaster *r,const StrokeInst *strokes,bool overlay) {
    UiGpu *g=r->g;
    const UiLastFrame *f=&g->last_frame;
    uint32_t qi=overlay?f->base_q:0, qe=qi+(overlay?f->ov_q:f->base_q);
    uint32_t ti=overlay?f->base_t:0, te=ti+(overlay?f->ov_t:f->base_t);
    uint32_t si=overlay?f->base_s:0, se=si+(overlay?f->ov_s:f->base_s);
    uint32_t maxband=overlay?f->ov_max_band:f->base_max_band;
    const uint32_t *mask=overlay?f->ov_mask:f->base_mask;
    const UiGlyphBand *icons=overlay?f->ov_ig_bands:f->base_ig_bands;
    const UiGlyphBand *glyphs=overlay?f->ov_g_bands:f->base_g_bands;
    uint32_t icount=overlay?f->ov_ig_band_n:f->base_ig_band_n;
    uint32_t gcount=overlay?f->ov_g_band_n:f->base_g_band_n;
    uint32_t ii=0,gi=0;
    for(uint32_t band=maxband?ui_band_mask_next(mask,0u):0u;band<=maxband;
        band=ui_band_mask_next(mask,band+1u)) {
        while(qi<qe && ui_draw_band(g->quads[qi].flags)==band) mt_quad(r,g->quads+qi++);
        while(ti<te && ui_tri_band(&g->tris[ti])==band) mt_triangle(r,g->tris+ti++);
        while(si<se && ui_stroke_band(&strokes[si])==band) mt_stroke(r,strokes+si++);
        if(!maxband) {
            mt_run_glyphs(r,f->base_g+f->ov_g+(overlay?f->base_ig:0),
                          overlay?f->ov_ig:f->base_ig,false);
            mt_run_glyphs(r,overlay?f->base_g:0,overlay?f->ov_g:f->base_g,true);
            break;
        }
        if(ii<icount && icons[ii].band==band) {
            mt_run_glyphs(r,icons[ii].first,icons[ii].count,false);
            ii++;
        }
        if(gi<gcount && glyphs[gi].band==band) {
            mt_run_glyphs(r,glyphs[gi].first,glyphs[gi].count,true);
            gi++;
        }
    }
}

// Each worker owns complete rows. Only the caller touches Win32/DirectWrite.
// The frame, glyph atlas and band lists are immutable until all workers finish.
static void CALLBACK mt_paint_rows(PTP_CALLBACK_INSTANCE instance,void *context,PTP_WORK work) {
    (void)instance; (void)work;
    MtFrame *job=context;
    MtRaster r=job->raster;
    for(;;) {
        r.y0=InterlockedExchangeAdd(&job->next,32);
        if (r.y0>=r.height) return;
        r.y1=r.y0+32 < r.height ? r.y0+32 : r.height;
        for (size_t i=(size_t)r.y0*r.width;i<(size_t)r.y1*r.width;i++) r.pixels[i]=job->clear;
        mt_layer(&r,job->strokes,false);
        mt_layer(&r,job->strokes,true);
    }
}

bool mt_repaint(UiGpu *g, HDC dc) {
    if(!g || !g->mt_pixels || !g->last_frame.valid || !dc) return false;
    BITMAPINFO info={0};
    info.bmiHeader.biSize=sizeof(BITMAPINFOHEADER);
    info.bmiHeader.biWidth=(LONG)g->px_w;
    info.bmiHeader.biHeight=-(LONG)g->px_h;
    info.bmiHeader.biPlanes=1;
    info.bmiHeader.biBitCount=32;
    info.bmiHeader.biCompression=BI_RGB;
    return SetDIBitsToDevice(dc,0,0,g->px_w,g->px_h,0,0,0,g->px_h,
                             g->mt_pixels,&info,DIB_RGB_COLORS)!=0;
}

static uint64_t mt_present(UiGpu *g,const StrokeInst *strokes,bool offscreen,uint64_t start) {
    InitOnceExecuteOnce(&mt_tables,mt_init_tables,NULL,NULL);
    MtFrame job={
        .raster={g,g->mt_pixels,(int)g->px_w,(int)g->px_h,0,0,
            (float)g->px_w/g->width_pt,(float)g->px_h/g->height_pt,
            1.f/g->scale,g->last_frame.clip_cnt},
        .strokes=strokes,
        .clear=g->theme_light?0xffecececu:0xff161618u,
    };
    SYSTEM_INFO info;
    GetSystemInfo(&info);
    DWORD n=info.dwNumberOfProcessors;
    if(n>12) n=12;
    PTP_WORK work=n>1?CreateThreadpoolWork(mt_paint_rows,&job,NULL):NULL;
    if(work) for(DWORD i=1;i<n;i++) SubmitThreadpoolWork(work);
    mt_paint_rows(NULL,&job,NULL);
    if(work) {
        WaitForThreadpoolWorkCallbacks(work,FALSE);
        CloseThreadpoolWork(work);
    }
    g->last_frame.valid=true;
    if(!offscreen) {
        HWND hwnd=(HWND)g->surf.hwnd;
        HDC dc=GetDC(hwnd);
        if(dc) {
            mt_repaint(g,dc);
            ReleaseDC(hwnd,dc);
        }
    }
    uint64_t elapsed=now_us()-start;
    return elapsed?elapsed:1;
}
