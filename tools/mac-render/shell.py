"""Stage MimoTrip's AppKit host on top of the pinned Blood native host."""


def launch(mac):
    path = mac / "shell_mac.m"
    src = path.read_text("utf8")

    def edit(before, after):
        nonlocal src
        if src.count(before) != 1:
            raise ValueError("Review the updated macOS host at " + before[:52])
        src = src.replace(before, after)

    # Complete AppKit startup with a real empty menu. Populate the menu in
    # place if AppKit left it empty. Preserve the entire standard responder
    # chain and all menu shortcuts before processing the first event.
    edit("""    build_native_menus(g_app_delegate, resolve_app_name(bundle));
    [NSApp finishLaunching];""", """    [NSApp setMainMenu:[NSMenu new]];
    [NSApp finishLaunching];
    build_native_menus(g_app_delegate, resolve_app_name(bundle));""")
    edit("""    NSMenu *menubar = [[NSMenu alloc] init];
    [NSApp setMainMenu:menubar];""", """    NSMenu *menubar = NSApp.mainMenu;
    if (!menubar || menubar.numberOfItems) {
        menubar = [NSMenu new];
        NSApp.mainMenu = menubar;
    }""")

    # MimoTrip paints an opaque sidebar in Metal. Only construct a native
    # sidebar material if a future frame requests one. Keep the original view
    # order for glass, hosted controls, IME and the overlay pass.
    start = src.index("        // Real NSVisualEffectView behind")
    end = src.index("        // Strictly opaque backing", start)
    src = src[:start] + src[end:]
    edit("        s->vibrancy = vev;\n", "")
    edit("""    if (s->vibrancy) {
        s->vibrancy.frame""", """    if (side > 0 && !s->vibrancy && s->window.contentView && s->metal_view) {
        NSVisualEffectView *material = [[NSVisualEffectView alloc]
            initWithFrame:NSMakeRect(0, 0, side, size.height)];
        material.material = NSVisualEffectMaterialSidebar;
        material.blendingMode = NSVisualEffectBlendingModeBehindWindow;
        material.state = NSVisualEffectStateFollowsWindowActiveState;
        BOOL light = [s->window.appearance.name isEqualToString:NSAppearanceNameAqua];
        material.appearance = [NSAppearance appearanceNamed:light
            ? NSAppearanceNameVibrantLight : NSAppearanceNameVibrantDark];
        material.autoresizingMask = NSViewHeightSizable;
        [s->window.contentView addSubview:material positioned:NSWindowBelow relativeTo:nil];
        s->vibrancy = material;
    }
    if (s->vibrancy) {
        s->vibrancy.frame""")
    edit("s->vibrancy.hidden = side <= 0.0;", "s->vibrancy.hidden = s->glass_was_active || side <= 0.0;")
    edit("    NSAppearance *vib_ap = [NSAppearance appearanceNamed:vib_name];",
         "    NSAppearance *vib_ap = (s->vibrancy || s->frost_view || s->glass_view)\n"
         "        ? [NSAppearance appearanceNamed:vib_name] : nil;")
    # The dashboard is a keyboard responder, but does not edit text. AppKit
    # otherwise instantiates a full input method as soon as the window is
    # key. Enable the standard context on the first Blood editing cursor and
    # keep it alive thereafter for composition, dictation and key repeats.
    edit("@interface UiMetalView () <NSUserInterfaceValidations>",
         """@interface UiMetalView () <NSUserInterfaceValidations>
@property(nonatomic) BOOL mimoHasEditor;
- (void)mimoBeginEditing;""")
    edit("@implementation UiMetalView\n", """@implementation UiMetalView
- (NSTextInputContext *)inputContext {
    return self.mimoHasEditor ? [super inputContext] : nil;
}
- (void)mimoBeginEditing {
    if (self.mimoHasEditor) return;
    self.mimoHasEditor = YES;
    NSTextInputContext *context = self.inputContext;
    if (self.window.isKeyWindow && self.window.firstResponder == self) {
        [context activate];
    }
}
""")
    anchor = "    if (deactivated && !s->headless && s->metal_view) {"
    edit(anchor, """    if (next.active && !s->headless && [s->metal_view isKindOfClass:UiMetalView.class]) {
        [(UiMetalView *)s->metal_view mimoBeginEditing];
    }
""" + anchor)
    anchor = "        (void)[win makeFirstResponder:mv];"
    edit(anchor, anchor + """
        if (mv.inputContext != nil) {
            fprintf(stderr, "ime_repeat failed: eager input context\\n");
            blood_ui_close(h);
            return false;
        }""")
    anchor = "        bool ok = blood_ui_set_ime_cursor(h, &cur, 1u) != 0u;"
    edit(anchor, anchor + """
        if (!mv.inputContext || !mv.mimoHasEditor) ok = false;""")
    path.write_text(src, "utf8")
