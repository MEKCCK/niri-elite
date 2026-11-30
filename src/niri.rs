use std::cell::{Cell, LazyCell, RefCell};
use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use std::{env, mem, thread};

use _server_decoration::server::org_kde_kwin_server_decoration_manager::Mode as KdeDecorationsMode;
use anyhow::{bail, ensure, Context};
use calloop::futures::Scheduler;
use niri_config::debug::PreviewRender;
use niri_config::gestures::HotCornerAction;
use niri_config::input::XkbFile;
use niri_config::output::{HdrMode, MaxBpc};
use niri_config::window_rule::VrrRule;
use niri_config::{
    Bind, Config, FloatOrInt, Key, Modifiers, OutputName, TrackLayout, WarpMouseToFocusMode,
    WorkspaceReference, Xkb,
};
use smithay::backend::allocator::Fourcc;
use smithay::backend::input::{InputTime, Keycode};
use smithay::backend::renderer::damage::OutputDamageTracker;
use smithay::backend::renderer::element::memory::{
    MemoryRenderBuffer, MemoryRenderBufferRenderElement,
};
use smithay::backend::renderer::element::utils::{
    select_dmabuf_feedback, CropRenderElement, Relocate, RelocateRenderElement,
    RescaleRenderElement,
};
use smithay::backend::renderer::element::{
    default_primary_scanout_output_compare, Element, Id, Kind, PrimaryScanoutOutput, RenderElement,
    RenderElementStates,
};
use smithay::backend::renderer::gles::GlesRenderer;
use smithay::backend::renderer::sync::SyncPoint;
use smithay::backend::renderer::Color32F;
use smithay::desktop::utils::{
    bbox_from_surface_tree, output_update, send_dmabuf_feedback_surface_tree,
    send_frames_surface_tree, surface_presentation_feedback_flags_from_states,
    surface_primary_scanout_output, take_presentation_feedback_surface_tree,
    under_from_surface_tree, update_surface_primary_scanout_output, with_surfaces_surface_tree,
    OutputPresentationFeedback,
};
use smithay::desktop::{
    find_popup_root_surface, layer_map_for_output, LayerMap, LayerSurface, PopupGrab, PopupManager,
    PopupUngrabStrategy, Space, Window, WindowSurfaceType,
};
use smithay::input::keyboard::{KeymapFile, Layout as KeyboardLayout, LedState, XkbConfig};
use smithay::input::pointer::{
    CursorIcon, CursorImageStatus, CursorImageSurfaceData, Focus,
    GrabStartData as PointerGrabStartData, MotionEvent,
};
use smithay::input::tablet::TabletSeatTrait;
use smithay::input::{Seat, SeatState};
use smithay::output::{self, Output, OutputModeSource, PhysicalProperties, Subpixel, WeakOutput};
use smithay::reexports::calloop::generic::Generic;
use smithay::reexports::calloop::timer::{TimeoutAction, Timer};
use smithay::reexports::calloop::{
    Interest, LoopHandle, LoopSignal, Mode, PostAction, RegistrationToken,
};
use smithay::reexports::wayland_protocols::ext::session_lock::v1::server::ext_session_lock_v1::ExtSessionLockV1;
use smithay::reexports::wayland_protocols::wp::tearing_control::v1::server::wp_tearing_control_v1::PresentationHint;
use smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel::WmCapabilities;
use smithay::reexports::wayland_protocols_misc::server_decoration as _server_decoration;
use smithay::reexports::wayland_protocols_wlr::screencopy::v1::server::zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1;
use smithay::reexports::wayland_server::backend::{
    ClientData, ClientId, DisconnectReason, GlobalId,
};
use smithay::reexports::wayland_server::protocol::wl_shm;
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::reexports::wayland_server::{Client, Display, DisplayHandle, Resource};
use smithay::utils::{
    Buffer as BufferCoords, ClockSource, IsAlive as _, Logical, Monotonic, Physical, Point,
    Rectangle, Scale, Size, Transform, SERIAL_COUNTER,
};
use smithay::wayland::background_effect::BackgroundEffectState;
use smithay::wayland::compositor::{
    get_parent, with_states, with_surface_tree_downward, Barrier, CompositorClientState,
    CompositorHandler,
    CompositorState, HookId, SurfaceData, TraversalAction,
};
use smithay::wayland::cursor_shape::CursorShapeManagerState;
use smithay::wayland::dmabuf::DmabufState;
use smithay::wayland::drm_syncobj::{supports_syncobj_eventfd, DrmSyncobjState};
use smithay::wayland::fifo::{FifoBarrierCachedState, FifoManagerState};
use smithay::wayland::fractional_scale::FractionalScaleManagerState;
use smithay::wayland::idle_inhibit::IdleInhibitManagerState;
use smithay::wayland::idle_notify::IdleNotifierState;
use smithay::wayland::image_capture_source::{
    ImageCaptureSource, ImageCaptureSourceState, OutputCaptureSourceState,
};
use smithay::wayland::image_copy_capture::{CaptureFailureReason, ImageCopyCaptureState};
use smithay::wayland::input_method::{InputMethodManagerState, InputMethodSeat};
use smithay::wayland::keyboard_shortcuts_inhibit::{
    KeyboardShortcutsInhibitState, KeyboardShortcutsInhibitor,
};
use smithay::wayland::output::OutputManagerState;
use smithay::wayland::pointer_constraints::{with_pointer_constraint, PointerConstraintsState};
use smithay::wayland::pointer_gestures::PointerGesturesState;
use smithay::wayland::pointer_warp::PointerWarpManager;
use smithay::wayland::presentation::PresentationState;
use smithay::wayland::relative_pointer::RelativePointerManagerState;
use smithay::wayland::security_context::SecurityContextState;
use smithay::wayland::selection::data_device::{set_data_device_selection, DataDeviceState};
use smithay::wayland::selection::ext_data_control::DataControlState as ExtDataControlState;
use smithay::wayland::selection::primary_selection::PrimarySelectionState;
use smithay::wayland::selection::wlr_data_control::DataControlState as WlrDataControlState;
use smithay::wayland::session_lock::{LockSurface, SessionLockManagerState, SessionLocker};
use smithay::wayland::shell::kde::decoration::KdeDecorationState;
use smithay::wayland::shell::wlr_layer::{self, Layer, WlrLayerShellState};
use smithay::wayland::shell::xdg::decoration::XdgDecorationState;
use smithay::wayland::shell::xdg::XdgShellState;
use smithay::wayland::shm::ShmState;
#[cfg(test)]
use smithay::wayland::single_pixel_buffer::SinglePixelBufferState;
use smithay::wayland::socket::ListeningSocketSource;
use smithay::wayland::tablet_manager::TabletManagerState;
use smithay::reexports::wayland_protocols::wp::content_type::v1::server::wp_content_type_v1::Type as ContentType;
use smithay::wayland::content_type::{ContentTypeState, ContentTypeSurfaceCachedState};
use smithay::wayland::tearing_control::{TearingControlState, TearingControlSurfaceCachedState};
use smithay::wayland::text_input::TextInputManagerState;
use smithay::wayland::viewporter::ViewporterState;
use smithay::wayland::virtual_keyboard::VirtualKeyboardManagerState;
use smithay::wayland::virtual_pointer::VirtualPointerManagerState;
use smithay::wayland::xdg_activation::XdgActivationState;
use smithay::wayland::xdg_foreign::XdgForeignState;
use wayland_server::protocol::wl_output::WlOutput;

#[cfg(feature = "dbus")]
use crate::a11y::A11y;
use crate::animation::{Animation, Clock};
use crate::backend::tty::SurfaceDmabufFeedback;
use crate::backend::{Backend, Headless, OutputHdrCaps, RenderResult, Tty, Winit};
use crate::cursor::{CursorManager, CursorTextureCache, RenderCursor, XCursor};
#[cfg(feature = "dbus")]
use crate::dbus::freedesktop_locale1::Locale1ToNiri;
#[cfg(feature = "dbus")]
use crate::dbus::freedesktop_login1::Login1ToNiri;
#[cfg(feature = "dbus")]
use crate::dbus::gnome_shell::{GlobalShortcutsPortalBinds, ShellToNiri};
#[cfg(feature = "dbus")]
use crate::dbus::gnome_shell_introspect::{self, IntrospectToNiri, NiriToIntrospect};
#[cfg(feature = "dbus")]
use crate::dbus::gnome_shell_screenshot::ScreenshotToNiri;
use crate::frame_clock::FrameClock;
use crate::handlers::image_copy_capture::{
    self as image_copy_capture_impl, CursorCaptureGeometry, ImageCopyCursorSession,
    ImageCopySession,
};
use crate::handlers::virtual_keyboard::VirtualKeyboardKeymap;
use crate::handlers::{configure_lock_surface, XDG_ACTIVATION_TOKEN_TIMEOUT};
use crate::input::pick_color_grab::PickColorGrab;
use crate::input::scroll_swipe_gesture::ScrollSwipeGesture;
use crate::input::scroll_tracker::ScrollTracker;
use crate::input::{
    apply_libinput_settings, mods_with_finger_scroll_binds, mods_with_horizontal_wheel_binds,
    mods_with_mouse_binds, mods_with_tablet_stylus_binds, mods_with_vertical_wheel_binds,
    TabletData,
};
use crate::ipc::server::IpcServer;
use crate::layer::mapped::LayerSurfaceRenderElement;
use crate::layer::MappedLayer;
use crate::layout::tile::TileRenderElement;
use crate::layout::workspace::{Workspace, WorkspaceId};
use crate::layout::{
    HitType, Layout, LayoutElement as _, LayoutElementRenderElement, MonitorRenderElement,
};
use crate::niri_render_elements;
use crate::protocols::ext_workspace::{self, ExtWorkspaceManagerState};
use crate::protocols::foreign_toplevel::{self, ForeignToplevelManagerState};
use smithay::wayland::color::management::{
    ColorManagementState, ColorManagementSurfaceCachedState, Feature, ImageDescription,
    Primaries as CmPrimaries, PrimariesOption as CmPrimariesOption, RenderIntent as CmRenderIntent,
    TransferFunction as CmTransferFunction,
};
use crate::protocols::gamma_control::GammaControlManagerState;
use crate::protocols::kde_blur::KdeBlurState;
use crate::protocols::mutter_x11_interop::MutterX11InteropManagerState;
use crate::protocols::output_management::OutputManagementManagerState;
use crate::protocols::screencopy::{Screencopy, ScreencopyManagerState};
use crate::render_helpers::blend::{
    set_sdr_capture_blend, BlendSurfaceRenderElement, DEFAULT_REFERENCE_LUMINANCE,
};
use crate::render_helpers::blur::BlurOptions;
use crate::render_helpers::debug::push_opaque_regions;
use crate::render_helpers::primary_gpu_texture::PrimaryGpuTextureRenderElement;
use crate::render_helpers::renderer::NiriRenderer;
use crate::render_helpers::solid_color::{SolidColorBuffer, SolidColorRenderElement};
use crate::render_helpers::surface::push_elements_from_surface_tree;
use crate::render_helpers::texture::{TextureBuffer, TextureRenderElement};
use crate::render_helpers::xray::{Xray, XrayPos};
use crate::render_helpers::{
    encompassing_geo, render_and_download, render_to_encompassing_texture,
    render_to_shm, render_to_texture, render_to_vec, shaders, CaptureBuffer, RenderCtx,
    RenderIntent, RenderTarget,
};
#[cfg(feature = "xdp-gnome-screencast")]
use crate::screencasting::Screencasting;
use crate::ui::config_error_notification::ConfigErrorNotification;
use crate::ui::exit_confirm_dialog::{ExitConfirmDialog, ExitConfirmDialogRenderElement};
use crate::ui::hotkey_overlay::HotkeyOverlay;
use crate::ui::mru::{MruCloseRequest, WindowMruUi, WindowMruUiRenderElement};
use crate::ui::pick_color_ui::{clamp_to_output, PickColorUi, Region as PickColorRegion};
use crate::ui::screen_transition::{self, ScreenTransition};
#[cfg(feature = "xdp-gnome-screencast")]
use crate::ui::screencast_picker::{PickerCandidate, ScreenCastPickerUi};
use crate::ui::screencast_picker::{ScreenCastPickerRenderElement, PREVIEW_FRAME_INTERVAL};
use crate::ui::screenshot_ui::{
    OutputScreenshot, ScreenshotPathReplySender, ScreenshotPortalError, ScreenshotReplySender,
    ScreenshotSelectionReplySender, ScreenshotUi, ScreenshotUiRenderElement,
};
use crate::utils::scale::{closest_representable_scale, guess_monitor_scale};
use crate::utils::spawning::{CHILD_DISPLAY, CHILD_ENV};
use crate::utils::vblank_throttle::VBlankThrottle;
use crate::utils::watcher::Watcher;
use crate::utils::xwayland::satellite::Satellite;
use crate::utils::{
    center, center_f64, get_monotonic_time, ipc_transform_to_smithay, is_mapped, logical_output,
    make_screenshot_path, output_matches_name, output_size, panel_orientation,
    send_scale_transform, winit_scale, write_png_rgba8, xwayland,
};
use crate::window::mapped::{MappedId, WindowCastRenderElements};
use crate::window::{InitialConfigureState, Mapped, ResolvedWindowRules, Unmapped, WindowRef};

const CLEAR_COLOR_LOCKED: [f32; 4] = [0.3, 0.1, 0.1, 1.];

/// How long to keep ignoring the power key after waking up.
///
/// Same as GNOME, which found 1 second to be too short on some devices:
/// https://mail.gnome.org/archives/commits-list/2018-October/msg05157.html
#[cfg(feature = "dbus")]
const POWER_KEY_IGNORE_AFTER_WAKE: Duration = Duration::from_secs(3);

/// Parts of the seat keyboard state that get reset when its keymap is replaced.
#[derive(Debug, Clone, Copy, Default)]
pub struct SavedKeyboardState {
    pub layout: Option<KeyboardLayout>,
    pub caps_lock: Option<bool>,
    pub num_lock: Option<bool>,
}

pub struct Niri {
    pub config: Rc<RefCell<Config>>,

    /// Output config from the config file.
    ///
    /// This does not include transient output config changes done via IPC. It is only used when
    /// reloading the config from disk to determine if the output configuration should be reloaded
    /// (and transient changes dropped).
    pub config_file_output_config: niri_config::Outputs,

    pub config_file_watcher: Option<Watcher>,

    pub event_loop: LoopHandle<'static, State>,
    pub scheduler: Scheduler<()>,
    pub stop_signal: LoopSignal,
    pub display_handle: DisplayHandle,

    /// Whether niri was run with `--session`
    pub is_session_instance: bool,

    /// Name of the Wayland socket.
    ///
    /// This is `None` when creating `Niri` without a Wayland socket.
    pub socket_name: Option<OsString>,

    pub start_time: Instant,

    /// Whether the at-startup=true window rules are active.
    pub is_at_startup: bool,

    /// Clock for driving animations.
    pub clock: Clock,

    // Each workspace corresponds to a Space. Each workspace generally has one Output mapped to it,
    // however it may have none (when there are no outputs connected) or multiple (when mirroring).
    pub layout: Layout<Mapped>,

    // This space does not actually contain any windows, but all outputs are mapped into it
    // according to their global position.
    pub global_space: Space<Window>,

    /// Mapped outputs, sorted by their name and position.
    pub sorted_outputs: Vec<Output>,

    // Windows which don't have a buffer attached yet.
    pub unmapped_windows: HashMap<WlSurface, Unmapped>,

    /// Layer surfaces which don't have a buffer attached yet.
    pub unmapped_layer_surfaces: HashSet<WlSurface>,

    /// Extra data for mapped layer surfaces.
    pub mapped_layer_surfaces: HashMap<LayerSurface, MappedLayer>,

    // Cached root surface for every surface, so that we can access it in destroyed() where the
    // normal get_parent() is cleared out.
    pub root_surface: HashMap<WlSurface, WlSurface>,

    // Dmabuf readiness pre-commit hook for a surface.
    pub dmabuf_pre_commit_hook: HashMap<WlSurface, HookId>,

    /// Clients to notify about their blockers being cleared.
    pub blocker_cleared_tx: Sender<Client>,
    pub blocker_cleared_rx: Receiver<Client>,

    pub output_state: HashMap<Output, OutputState>,

    // When false, we're idling with monitors powered off.
    pub monitors_active: bool,

    /// Whether the laptop lid is closed.
    ///
    /// Libinput guarantees that the lid switch starts in open state, and if it was closed during
    /// startup, libinput will immediately send a closed event.
    pub is_lid_closed: bool,
    /// Power key presses before this time get ignored. Set while asleep, and for a bit after
    /// waking up since the press that woke the system up may arrive after logind says it's awake.
    pub ignore_power_key_until: Option<Duration>,

    /// Runtime toggle for touchpad disabled state (combined with config.touchpad.off).
    pub touchpad_disabled_by_toggle: bool,

    pub devices: HashSet<input::Device>,
    pub tablets: HashMap<input::Device, TabletData>,
    pub touch: HashSet<input::Device>,

    // Shake-to-enlarge tracking
    pub pointer_shake_energy: f64,
    pub pointer_last_position: Option<smithay::utils::Point<f64, smithay::utils::Logical>>,
    pub pointer_last_time: Option<std::time::Instant>,
    pub pointer_enlarged_until: Option<std::time::Instant>,
    pub pointer_scale_animation: Option<crate::animation::Animation>,
    pub pointer_grow_zoom: f64,

    // Magnifier
    pub magnifier_active: bool,
    pub magnifier_zoom: f64,
    pub magnifier_animation: Option<crate::animation::Animation>,
    pub magnifier_capture: Cell<bool>,
    /// Set while capturing the screen for the color picker magnifier, to leave it out.
    pub pick_color_capture: Cell<bool>,
    pub magnifier_center: RefCell<Option<(WeakOutput, Point<i32, Physical>)>>,
    /// Movement of the shown magnifier center towards `magnifier_center`.
    pub magnifier_center_anim: Option<MagnifierCenterAnim>,

    /// Output capture sessions. Kept out of the protocol state because each one needs a damage
    /// tracker and is handled in the redraw loop.
    pub image_copy_sessions: Vec<ImageCopySession>,

    /// Cursor capture sessions, same as above.
    pub image_copy_cursor_sessions: Vec<ImageCopyCursorSession>,

    // Smithay state.
    pub compositor_state: CompositorState,
    pub xdg_shell_state: XdgShellState,
    pub xdg_decoration_state: XdgDecorationState,
    pub kde_decoration_state: KdeDecorationState,
    pub layer_shell_state: WlrLayerShellState,
    pub session_lock_state: SessionLockManagerState,
    pub foreign_toplevel_state: ForeignToplevelManagerState,
    pub ext_workspace_state: ExtWorkspaceManagerState,
    pub screencopy_state: ScreencopyManagerState,
    pub image_capture_source_state: ImageCaptureSourceState,
    pub output_capture_source_state: OutputCaptureSourceState,
    pub image_copy_capture_state: ImageCopyCaptureState,
    pub output_management_state: OutputManagementManagerState,
    pub viewporter_state: ViewporterState,
    pub background_effect_state: BackgroundEffectState,
    pub kde_blur_state: KdeBlurState,
    pub xdg_foreign_state: XdgForeignState,
    pub shm_state: ShmState,
    pub output_manager_state: OutputManagerState,
    pub dmabuf_state: DmabufState,
    pub syncobj_state: Option<DrmSyncobjState>,
    pub fractional_scale_manager_state: FractionalScaleManagerState,
    pub seat_state: SeatState<State>,
    pub tablet_state: TabletManagerState,
    pub text_input_state: TextInputManagerState,
    pub input_method_state: InputMethodManagerState,
    pub keyboard_shortcuts_inhibit_state: KeyboardShortcutsInhibitState,
    pub virtual_keyboard_state: VirtualKeyboardManagerState,
    pub virtual_pointer_state: VirtualPointerManagerState,
    pub pointer_gestures_state: PointerGesturesState,
    pub relative_pointer_state: RelativePointerManagerState,
    pub pointer_constraints_state: PointerConstraintsState,
    pub pointer_warp_manager: PointerWarpManager,
    pub idle_notifier_state: IdleNotifierState<State>,
    pub idle_inhibit_manager_state: IdleInhibitManagerState,
    pub data_device_state: DataDeviceState,
    pub primary_selection_state: PrimarySelectionState,
    pub wlr_data_control_state: WlrDataControlState,
    pub ext_data_control_state: ExtDataControlState,
    pub popups: PopupManager,
    pub popup_grab: Option<PopupGrabState>,
    /// The agent seat, unless turned off in the config. Only read at startup, since clients like
    /// GTK 3 ignore seats that appear later.
    #[cfg(feature = "agent")]
    pub agent: Option<crate::agent::AgentState>,
    pub presentation_state: PresentationState,
    pub tearing_control_state: TearingControlState,
    pub content_type_state: ContentTypeState,
    pub security_context_state: SecurityContextState,
    pub gamma_control_manager_state: GammaControlManagerState,
    pub color_management_state: ColorManagementState,
    pub activation_state: XdgActivationState,
    pub mutter_x11_interop_state: MutterX11InteropManagerState,
    pub fifo_manager_state: FifoManagerState,

    // This will not work as is outside of tests, so it is gated with #[cfg(test)] for now. In
    // particular, shaders will need to learn about the single pixel buffer. Also, it must be
    // verified that a black single-pixel-buffer background lets the foreground surface to be
    // unredirected.
    //
    // https://github.com/niri-wm/niri/issues/619
    #[cfg(test)]
    pub single_pixel_buffer_state: SinglePixelBufferState,

    pub seat: Seat<State>,
    /// Scancodes of the keys to suppress.
    pub suppressed_keys: HashSet<Keycode>,
    /// Button codes of the mouse buttons to suppress.
    pub suppressed_buttons: HashSet<u32>,
    /// Binds whose release action is pending, keyed by the key code.
    pub pending_release_binds: HashMap<Keycode, Bind>,
    /// Same as `pending_release_binds`, but for mouse buttons, keyed by the button code.
    pub pending_mouse_release_binds: HashMap<u32, Bind>,
    /// Same as `pending_release_binds`, but for tablet tool buttons, keyed by the button code.
    pub pending_tablet_release_binds: HashMap<u32, Bind>,
    pub bind_cooldown_timers: HashMap<Key, RegistrationToken>,
    pub bind_repeat_timer: Option<RegistrationToken>,
    pub keyboard_focus: KeyboardFocus,
    pub layer_shell_on_demand_focus: Option<LayerSurface>,
    pub grid_mouse_focus: GridMouseFocus,
    pub idle_inhibiting_surfaces: HashSet<WlSurface>,
    pub is_fdo_idle_inhibited: Arc<AtomicBool>,
    pub keyboard_shortcuts_inhibiting_surfaces: HashMap<WlSurface, KeyboardShortcutsInhibitor>,

    /// Most recent XKB settings from org.freedesktop.locale1.
    pub xkb_from_locale1: Option<Xkb>,

    /// Virtual keyboard for which the keymap is currently active on the seat,
    /// if any.
    ///
    /// Note that the keymap may be changed by the client at any time, and it
    /// only gets activated on the next key/modifier event from the virtual
    /// keyboard.
    pub virtual_keyboard_keymap: Option<VirtualKeyboardKeymap>,
    /// Configured (non-virtual-keyboard) keymap as XKB_KEYMAP_FORMAT_TEXT_V1.
    ///
    /// Computed lazily from the seat while no virtual keyboard keymap is
    /// active, and cleared whenever the configured keymap changes. Used to
    /// compare against virtual keyboard keymaps, and to switch back to it
    /// afterwards without going through the config again.
    pub configured_keymap: Option<KeymapFile>,

    pub cursor_manager: CursorManager,
    pub cursor_texture_cache: CursorTextureCache,
    pub cursor_shape_manager_state: CursorShapeManagerState,
    pub dnd_icon: Option<DndIcon>,
    /// Outputs that the pointer (along with its DnD icon) overlaps.
    pub outputs_overlapping_pointer: Vec<Output>,
    /// Contents under pointer.
    ///
    /// Periodically updated: on motion and other events and in the loop callback. If you require
    /// the real up-to-date contents somewhere, it's better to recompute on the spot.
    ///
    /// This is not pointer focus. I.e. during a click grab, the pointer focus remains on the
    /// client with the grab, but this field will keep updating to the latest contents as if no
    /// grab was active.
    ///
    /// This is primarily useful for emitting pointer motion events for surfaces that move
    /// underneath the cursor on their own (i.e. when the tiling layout moves). In this case, not
    /// taking grabs into account is expected, because we pass the information to pointer.motion()
    /// which passes it down through grabs, which decide what to do with it as they see fit.
    pub pointer_contents: PointContents,
    pub pointer_visibility: PointerVisibility,
    pub pointer_inactivity_timer: Option<RegistrationToken>,
    /// Whether the pointer inactivity timer got reset this event loop iteration.
    ///
    /// Used for limiting the reset to once per iteration, so that it's not spammed with high
    /// resolution mice.
    pub pointer_inactivity_timer_got_reset: bool,
    /// Whether the (idle notifier) activity was notified this event loop iteration.
    ///
    /// Used for limiting the notify to once per iteration, so that it's not spammed with high
    /// resolution mice.
    pub notified_activity_this_iteration: bool,
    pub pointer_inside_hot_corner: bool,
    pub pointer_constraint_position_hint: Option<Point<f64, Logical>>,
    pub tablet_cursor_location: Option<Point<f64, Logical>>,
    pub gesture_swipe_3f_cumulative: Option<(f64, f64)>,
    pub overview_scroll_swipe_gesture: ScrollSwipeGesture,
    pub vertical_wheel_tracker: ScrollTracker,
    pub horizontal_wheel_tracker: ScrollTracker,
    pub mods_with_mouse_binds: HashSet<Modifiers>,
    pub mods_with_horizontal_wheel_binds: HashSet<Modifiers>,
    pub mods_with_vertical_wheel_binds: HashSet<Modifiers>,
    pub mods_with_tablet_stylus_binds: HashSet<Modifiers>,
    pub vertical_finger_scroll_tracker: ScrollTracker,
    pub horizontal_finger_scroll_tracker: ScrollTracker,
    pub mods_with_finger_scroll_binds: HashSet<Modifiers>,

    pub lock_state: LockState,

    // State that we last sent to the logind LockedHint.
    pub locked_hint: Option<bool>,

    pub screenshot_ui: ScreenshotUi,
    pub pick_color_ui: PickColorUi,
    pub config_error_notification: ConfigErrorNotification,
    pub hotkey_overlay: HotkeyOverlay,
    pub exit_confirm_dialog: ExitConfirmDialog,
    #[cfg(feature = "dbus")]
    pub global_shortcuts_portal_binds: GlobalShortcutsPortalBinds,

    pub window_mru_ui: WindowMruUi,
    pub pending_mru_commit: Option<PendingMruCommit>,

    #[cfg(feature = "xdp-gnome-screencast")]
    pub screen_cast_picker: ScreenCastPickerUi,

    pub pick_window: Option<async_channel::Sender<Option<MappedId>>>,
    pub pick_color: Option<async_channel::Sender<Option<niri_ipc::PickedColor>>>,

    pub debug_draw_opaque_regions: bool,
    pub debug_draw_damage: bool,

    #[cfg(feature = "dbus")]
    pub dbus: Option<crate::dbus::DBusServers>,
    #[cfg(feature = "dbus")]
    pub a11y_manager: Option<crate::dbus::freedesktop_a11y::Manager>,
    #[cfg(feature = "dbus")]
    pub a11y: A11y,
    #[cfg(feature = "dbus")]
    pub inhibit_power_key_fd: Option<zbus::zvariant::OwnedFd>,
    #[cfg(feature = "dbus")]
    pub gnome_shell: Option<crate::dbus::gnome_shell::Shell>,

    pub ipc_server: Option<IpcServer>,
    pub ipc_outputs_changed: bool,

    pub satellite: Option<Satellite>,

    #[cfg(feature = "xdp-gnome-screencast")]
    pub casting: Screencasting,

    #[cfg(test)]
    pub test_action_count: usize,
}

smithay::delegate_dispatch2!(State);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PointerVisibility {
    /// The pointer is visible.
    Visible,
    /// The pointer is invisible, but retains its focus.
    ///
    /// This state is set temporarily after auto-hiding the pointer to keep tooltips open and grabs
    /// ongoing.
    Hidden,
    /// The pointer is invisible and cannot focus.
    ///
    /// Corresponds to a fully disabled pointer, for example after a touchscreen input, or after
    /// the pointer contents changed in a Hidden state.
    Disabled,
}

impl PointerVisibility {
    pub fn is_visible(&self) -> bool {
        matches!(self, Self::Visible)
    }
}

#[derive(Debug)]
pub struct DndIcon {
    pub surface: WlSurface,
    pub offset: Point<i32, Logical>,
}

pub struct OutputState {
    pub global: GlobalId,
    pub frame_clock: FrameClock,
    pub redraw_state: RedrawState,
    pub on_demand_vrr_enabled: bool,
    // After the last redraw, some ongoing animations still remain.
    pub unfinished_animations_remain: bool,
    /// Last sequence received in a vblank event.
    pub last_drm_sequence: Option<u32>,
    pub vblank_throttle: VBlankThrottle,
    /// Sequence for frame callback throttling.
    ///
    /// We want to send frame callbacks for each surface at most once per monitor refresh cycle.
    ///
    /// Even if a surface commit resulted in empty damage to the monitor, we want to delay the next
    /// frame callback until roughly when a VBlank would occur, had the monitor been damaged. This
    /// is necessary to prevent clients busy-looping with frame callbacks that result in empty
    /// damage.
    ///
    /// This counter wrapping-increments by 1 every time we move into the next refresh cycle, as
    /// far as frame callback throttling is concerned. Specifically, it happens:
    ///
    /// 1. Upon a successful DRM frame submission. Notably, we don't wait for the VBlank here,
    ///    because the client buffers are already "latched" at the point of submission. Even if a
    ///    client submits a new buffer right away, we will wait for a VBlank to draw it, which
    ///    means that busy looping is avoided.
    /// 2. If a frame resulted in empty damage, a timer is queued to fire roughly when a VBlank
    ///    would occur, based on the last presentation time and output refresh interval. Sequence
    ///    is incremented in that timer, before attempting a redraw or sending frame callbacks.
    pub frame_callback_sequence: u32,
    /// Solid color buffer for the backdrop that we use instead of clearing to avoid damage
    /// tracking issues and make screenshots easier.
    pub backdrop_buffer: SolidColorBuffer,
    pub xray: Xray,
    pub lock_render_state: LockRenderState,
    pub lock_surface: Option<LockSurface>,
    pub lock_color_buffer: SolidColorBuffer,
    screen_transition: Option<ScreenTransition>,
    /// Damage tracker used for the debug damage visualization.
    pub debug_damage_tracker: OutputDamageTracker,
    /// The blend-space image description last notified to color-management clients for this
    /// output, to avoid spurious `image_description_changed` events.
    pub blend_description: Option<ImageDescription>,
}

#[derive(Debug, Default)]
pub enum RedrawState {
    /// The compositor is idle.
    #[default]
    Idle,
    /// A redraw is queued.
    Queued,
    /// We submitted a frame to the KMS and waiting for it to be presented.
    WaitingForVBlank { redraw_needed: bool },
    /// We did not submit anything to KMS and made a timer to fire at the estimated VBlank.
    WaitingForEstimatedVBlank(RegistrationToken),
    /// A redraw is queued on top of the above.
    WaitingForEstimatedVBlankAndQueued(RegistrationToken),
}

pub struct PopupGrabState {
    pub root: WlSurface,
    pub grab: PopupGrab<State>,
    pub has_keyboard_grab: bool,
}

// The surfaces here are always toplevel surfaces focused as far as niri's logic is concerned, even
// when popup grabs are active (which means the real keyboard focus is on a popup descending from
// that toplevel surface).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyboardFocus {
    // Layout is focused by default if there's nothing else to focus.
    Layout {
        surface: Option<WlSurface>,
    },
    LayerShell {
        surface: WlSurface,
    },
    LockScreen {
        surface: Option<WlSurface>,
    },
    ScreenshotUi,
    #[cfg(feature = "xdp-gnome-screencast")]
    ScreenCastPicker,
    ExitConfirmDialog,
    Overview,
    Mru,
}

/// State of `grid-overview { focus-follows-mouse }`.
///
/// The pointer only takes the grid focus over once it moved far enough from where it was when the
/// focus was last set some other way: when the grid opened, by keyboard navigation, or by a layout
/// change. Then the focus follows every motion until it is set some other way again.
#[derive(Debug, Default)]
pub struct GridMouseFocus {
    /// The grid session this state belongs to, from [`Layout::grid_overview_open_count`].
    open_count: u64,
    /// The grid focus as of the last pointer motion.
    focus: Option<Window>,
    /// Where the pointer was when the focus was last set some other way, while the pointer
    /// hasn't moved far enough from there yet.
    anchor: Option<Point<f64, Logical>>,
}

#[derive(Default, Clone, PartialEq)]
pub struct PointContents {
    // Output under point.
    pub output: Option<Output>,
    // Surface under point and its location in the global coordinate space.
    //
    // Can be `None` even when `window` is set, for example when the pointer is over the niri
    // border around the window.
    pub surface: Option<(WlSurface, Point<f64, Logical>)>,
    // If surface belongs to a window, this is that window.
    pub window: Option<(Window, HitType)>,
    // If surface belongs to a layer surface, this is that layer surface.
    pub layer: Option<LayerSurface>,
    // Point is over a hot corner.
    pub hot_corner: Option<HotCornerAction>,
    // Point is over the overview.
    pub overview: bool,
}

#[derive(Debug, Default)]
pub enum LockState {
    #[default]
    Unlocked,
    WaitingForSurfaces {
        confirmation: SessionLocker,
        deadline_token: RegistrationToken,
    },
    Locking(SessionLocker),
    Locked(ExtSessionLockV1),
}

#[derive(PartialEq, Eq)]
pub enum LockRenderState {
    /// The output displays a normal session frame.
    Unlocked,
    /// The output displays a locked frame.
    Locked,
}

// Not related to the one in Smithay.
//
// This state keeps track of when a surface last received a frame callback.
struct SurfaceFrameThrottlingState {
    /// Output and sequence that the frame callback was last sent at.
    last_sent_at: RefCell<Option<(Output, u32)>>,
}

pub enum CenterCoords {
    Separately,
    Both,
    // Force centering even if the cursor is already in the rectangle.
    BothAlways,
}

#[derive(Clone, PartialEq, Eq)]
pub enum CastTarget {
    // Dynamic cast before selecting anything.
    Nothing,
    Output {
        output: WeakOutput,
        /// Cached name of the output.
        name: String,
    },
    Window {
        id: u64,
    },
}

impl CastTarget {
    pub fn output(output: &Output) -> Self {
        Self::Output {
            output: output.downgrade(),
            name: output.name(),
        }
    }

    pub fn matches_output(&self, weak: &WeakOutput) -> bool {
        matches!(self, CastTarget::Output { output, .. } if output == weak)
    }

    pub fn matches(&self, ipc: &niri_ipc::CastTarget) -> bool {
        use CastTarget::*;
        match (self, ipc) {
            (Nothing, niri_ipc::CastTarget::Nothing {}) => true,
            (Output { name, .. }, niri_ipc::CastTarget::Output { name: ipc_name }) => {
                name == ipc_name
            }
            (Window { id }, niri_ipc::CastTarget::Window { id: ipc_id }) => id == ipc_id,
            _ => false,
        }
    }

    pub fn make_ipc(&self) -> niri_ipc::CastTarget {
        use CastTarget::*;
        match self {
            Nothing => niri_ipc::CastTarget::Nothing {},
            Output { name, .. } => niri_ipc::CastTarget::Output { name: name.clone() },
            Window { id } => niri_ipc::CastTarget::Window { id: *id },
        }
    }
}

/// Pending update to a window's focus timestamp.
#[derive(Debug)]
pub struct PendingMruCommit {
    id: MappedId,
    token: RegistrationToken,
    stamp: Duration,
}

/// Animated movement of the locked magnifier center.
#[derive(Debug)]
pub struct MagnifierCenterAnim {
    output: WeakOutput,
    x: Animation,
    y: Animation,
}

impl MagnifierCenterAnim {
    /// Whether this animation moves the center of `output` towards `target`.
    ///
    /// Anything that sets the center some other way leaves a stale animation behind, which this
    /// tells apart.
    fn heads_to(&self, output: &Output, target: Point<i32, Physical>) -> bool {
        self.output.upgrade().as_ref() == Some(output)
            && self.x.to() == f64::from(target.x)
            && self.y.to() == f64::from(target.y)
    }

    fn value(&self) -> Point<f64, Physical> {
        Point::from((self.x.value(), self.y.value()))
    }

    fn current_velocity(&self) -> Point<f64, Physical> {
        Point::from((self.x.current_velocity(), self.y.current_velocity()))
    }

    fn is_done(&self) -> bool {
        self.x.is_done() && self.y.is_done()
    }
}

impl RedrawState {
    fn queue_redraw(self) -> Self {
        match self {
            RedrawState::Idle => RedrawState::Queued,
            RedrawState::WaitingForEstimatedVBlank(token) => {
                RedrawState::WaitingForEstimatedVBlankAndQueued(token)
            }

            // A redraw is already queued.
            value @ (RedrawState::Queued | RedrawState::WaitingForEstimatedVBlankAndQueued(_)) => {
                value
            }

            // We're waiting for VBlank, request a redraw afterwards.
            RedrawState::WaitingForVBlank { .. } => RedrawState::WaitingForVBlank {
                redraw_needed: true,
            },
        }
    }
}

impl Default for SurfaceFrameThrottlingState {
    fn default() -> Self {
        Self {
            last_sent_at: RefCell::new(None),
        }
    }
}

impl KeyboardFocus {
    pub fn surface(&self) -> Option<&WlSurface> {
        match self {
            KeyboardFocus::Layout { surface } => surface.as_ref(),
            KeyboardFocus::LayerShell { surface } => Some(surface),
            KeyboardFocus::LockScreen { surface } => surface.as_ref(),
            KeyboardFocus::ScreenshotUi => None,
            #[cfg(feature = "xdp-gnome-screencast")]
            KeyboardFocus::ScreenCastPicker => None,
            KeyboardFocus::ExitConfirmDialog => None,
            KeyboardFocus::Overview => None,
            KeyboardFocus::Mru => None,
        }
    }

    pub fn into_surface(self) -> Option<WlSurface> {
        match self {
            KeyboardFocus::Layout { surface } => surface,
            KeyboardFocus::LayerShell { surface } => Some(surface),
            KeyboardFocus::LockScreen { surface } => surface,
            KeyboardFocus::ScreenshotUi => None,
            #[cfg(feature = "xdp-gnome-screencast")]
            KeyboardFocus::ScreenCastPicker => None,
            KeyboardFocus::ExitConfirmDialog => None,
            KeyboardFocus::Overview => None,
            KeyboardFocus::Mru => None,
        }
    }

    pub fn is_layout(&self) -> bool {
        matches!(self, KeyboardFocus::Layout { .. })
    }

    pub fn is_overview(&self) -> bool {
        matches!(self, KeyboardFocus::Overview)
    }
}

pub struct State {
    pub backend: Backend,
    pub niri: Niri,
}

impl State {
    pub fn new(
        config: Config,
        event_loop: LoopHandle<'static, State>,
        stop_signal: LoopSignal,
        display: Display<State>,
        headless: bool,
        create_wayland_socket: bool,
        is_session_instance: bool,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let _span = tracy_client::span!("State::new");

        let config = Rc::new(RefCell::new(config));

        let has_display = env::var_os("WAYLAND_DISPLAY").is_some()
            || env::var_os("WAYLAND_SOCKET").is_some()
            || env::var_os("DISPLAY").is_some();

        let mut backend = if headless {
            let headless = Headless::new();
            Backend::Headless(headless)
        } else if has_display {
            let winit = Winit::new(config.clone(), event_loop.clone())?;
            Backend::Winit(winit)
        } else {
            let tty = Tty::new(config.clone(), event_loop.clone())
                .context("error initializing the TTY backend")?;
            Backend::Tty(tty)
        };

        let mut niri = Niri::new(
            config.clone(),
            event_loop,
            stop_signal,
            display,
            &backend,
            create_wayland_socket,
            is_session_instance,
        );
        backend.init(&mut niri);

        let mut state = Self { backend, niri };

        // Load the xkb_file config option if set by the user.
        state.load_xkb_file();
        // Initialize some IPC server state.
        state.ipc_keyboard_layouts_changed();
        // Focus the default monitor if set by the user.
        state.focus_default_monitor();

        Ok(state)
    }

    pub fn refresh_and_flush_clients(&mut self) {
        let _span = tracy_client::span!("State::refresh_and_flush_clients");

        self.refresh();

        // Advance animations to the current time (not target render time) before rendering outputs
        // in order to clear completed animations and render elements. Even if we're not rendering,
        // it's good to advance every now and then so the workspace clean-up and animations don't
        // build up (the 1 second frame callback timer will call this line).
        if self.niri.advance_animations() {
            self.update_keyboard_focus();
        }

        self.niri.redraw_queued_outputs(&mut self.backend);

        // Follow changing screen contents in the color picker magnifier: recapture right after
        // a frame was rendered. This only redraws when the captured pixels change, so it settles
        // once the screen stops changing.
        if self.niri.pick_color_ui.take_rendered() {
            let location = self.niri.seat.get_pointer().unwrap().current_location();
            self.update_pick_color_magnifier(location);
            self.niri.redraw_queued_outputs(&mut self.backend);
        }

        {
            let _span = tracy_client::span!("flush_clients");
            self.niri.display_handle.flush_clients().unwrap();
        }

        #[cfg(feature = "dbus")]
        self.niri.update_locked_hint();

        // Clear the time so it's fetched afresh next iteration.
        self.niri.clock.clear();
        self.niri.pointer_inactivity_timer_got_reset = false;
        self.niri.notified_activity_this_iteration = false;
    }

    // We monitor both libinput and logind: libinput is always there (including without DBus), but
    // it misses some switch events (e.g. after unsuspend) on some systems.
    pub fn set_lid_closed(&mut self, is_closed: bool) {
        if self.niri.is_lid_closed == is_closed {
            return;
        }

        debug!("laptop lid {}", if is_closed { "closed" } else { "opened" });
        self.niri.is_lid_closed = is_closed;
        self.backend.on_output_config_changed(&mut self.niri);
    }

    fn refresh(&mut self) {
        let _span = tracy_client::span!("State::refresh");

        // Handle commits for surfaces whose blockers cleared this cycle. This should happen before
        // layout.refresh() since this is where these surfaces handle commits.
        self.notify_blocker_cleared();

        // These should be called periodically, before flushing the clients.
        self.niri.popups.cleanup();
        self.refresh_popup_grab();
        self.update_keyboard_focus();

        // Should be called before refresh_layout() because that one will refresh other window
        // states and then send a pending configure.
        self.niri.refresh_window_states();

        // Needs to be called after updating the keyboard focus.
        self.niri.refresh_layout();

        self.niri.cursor_manager.check_cursor_image_surface_alive();
        self.niri.refresh_pointer_outputs();
        self.niri.global_space.refresh();
        self.niri.refresh_idle_inhibit();
        self.niri.refresh_color_management();
        self.refresh_pointer_contents();
        foreign_toplevel::refresh(self);
        ext_workspace::refresh(self);
        self.refresh_image_copy_capture();
        self.niri.refresh_image_copy_cursor_sessions();

        #[cfg(feature = "xdp-gnome-screencast")]
        self.niri.refresh_mapped_cast_outputs();
        // Should happen before refresh_window_rules(), but after anything that can start or stop
        // screencasts.
        self.niri.refresh_mapped_cast_window_rules();
        self.ipc_refresh_casts();

        self.niri.refresh_window_rules();
        self.refresh_ipc_outputs();
        self.ipc_refresh_layout();
        self.ipc_refresh_keyboard_layout_index();
        self.ipc_refresh_touchpad();

        // Needs to be called after updating the keyboard focus.
        #[cfg(feature = "dbus")]
        self.niri.refresh_a11y();
    }

    /// Stop sessions whose source is gone and sync buffer constraints. Runs as
    /// part of every refresh so constraints are correct before redrawing and so
    /// missing sources aren't missed.
    pub fn refresh_image_copy_capture(&mut self) {
        if self.niri.image_copy_sessions.is_empty()
            && self.niri.image_copy_cursor_sessions.is_empty()
        {
            return;
        }

        let _span = tracy_client::span!("State::refresh_image_copy_capture");

        // Dropping a session sends `stopped` and fails all of its pending frames.
        fn live_output(niri: &Niri, source: &ImageCaptureSource) -> Option<Output> {
            image_copy_capture_impl::source_output(source)
                .filter(|output| niri.output_state.contains_key(output))
        }

        let mut sessions = mem::take(&mut self.niri.image_copy_sessions);
        sessions.retain_mut(|s| {
            use image_copy_capture_impl::{output_capture_constraints, window_capture_constraints};

            let source = s.session.source();

            // This runs once per event loop iteration, and building the full
            // constraints is expensive. We only compare the size, so a change
            // in the dmabuf formats or device alone doesn't matter to us here
            // (and if it does, polling is not the way to check for it).
            let constraints = if let Some(id) = image_copy_capture_impl::source_mapped_id(&source) {
                let Some((mapped, o)) = self.niri.find_mapped_output_by_id(id) else {
                    // The window was closed.
                    return false;
                };
                let Some(output) = o else {
                    // All outputs are gone, but the window is there, so the stream will resume once
                    // an output reappears.
                    return true;
                };
                if !self.niri.output_state.contains_key(output) {
                    return false;
                }
                let scale = Scale::from(output.current_scale().fractional_scale());
                let size = mapped.capture_bbox(scale).size;
                let size = Size::<i32, BufferCoords>::from((size.w, size.h));
                if s.session
                    .current_constraints()
                    .is_some_and(|c| c.size == size)
                {
                    // The constraints match.
                    return true;
                }

                let render_node = self.backend.primary_render_node();
                self.backend.with_primary_renderer(|renderer| {
                    window_capture_constraints(renderer, render_node, mapped, output)
                })
            } else if let Some(output) = live_output(&self.niri, &source) {
                let Some(mode) = output.current_mode() else {
                    return false;
                };
                let size = Size::<i32, BufferCoords>::from((mode.size.w, mode.size.h));
                if s.session.current_constraints().map(|c| c.size) == Some(size) {
                    return true;
                }

                // The size changed, so build the full constraints and send them to the client
                // below.
                let render_node = self.backend.primary_render_node();
                self.backend
                    .with_primary_renderer(|renderer| {
                        output_capture_constraints(renderer, render_node, &output)
                    })
                    .flatten()
            } else {
                return false;
            };
            let Some(constraints) = constraints else {
                return false;
            };

            // Cannot capture a frame for outdated constraints, so fail it
            // before sending the new constraints (otherwise clients which
            // re-negotiate on failure may miss the new `done`).
            if let Some(frame) = s.pending_frame.take() {
                frame.fail(CaptureFailureReason::BufferConstraints);
            }
            s.session.update_constraints(constraints);

            true
        });
        // This shouldn't be possible since sessions are only added from the
        // ImageCopyCaptureHandler callbacks, which run in dispatch_clients()
        // (i.e., not in here), but append just in case it ever changes...
        if !self.niri.image_copy_sessions.is_empty() {
            error!("session added while refreshing image-copy-capture sessions");
            sessions.append(&mut self.niri.image_copy_sessions);
        }
        self.niri.image_copy_sessions = sessions;

        // Cursor session constraints are refreshed in render_cursor_for_capture().
        let mut cursor_sessions = mem::take(&mut self.niri.image_copy_cursor_sessions);
        cursor_sessions.retain(|s| {
            let source = s.session.source();

            if let Some(id) = image_copy_capture_impl::source_mapped_id(&source) {
                self.niri.find_mapped_output_by_id(id).is_some()
            } else {
                live_output(&self.niri, &source).is_some()
            }
        });
        // This shouldn't be possible since sessions are only added from the
        // ImageCopyCaptureHandler callbacks, which run in dispatch_clients()
        // (i.e., not in here), but append just in case it ever changes...
        if !self.niri.image_copy_cursor_sessions.is_empty() {
            error!("session added while refreshing image-copy-capture sessions");
            cursor_sessions.append(&mut self.niri.image_copy_cursor_sessions);
        }
        self.niri.image_copy_cursor_sessions = cursor_sessions;

        // Don't leak dead sessions (they take memory and smithay scans them
        // every time).
        self.niri.image_copy_capture_state.cleanup();
    }

    fn notify_blocker_cleared(&mut self) {
        let dh = self.niri.display_handle.clone();
        while let Ok(client) = self.niri.blocker_cleared_rx.try_recv() {
            trace!("calling blocker_cleared");
            self.client_compositor_state(&client)
                .blocker_cleared(self, &dh);
        }
    }

    pub fn move_cursor(&mut self, location: Point<f64, Logical>) {
        let mut under = match self.niri.pointer_visibility {
            PointerVisibility::Disabled => PointContents::default(),
            _ => self.niri.contents_under(location),
        };

        // Disable the hidden pointer if the contents underneath have changed.
        if !self.niri.pointer_visibility.is_visible() && self.niri.pointer_contents != under {
            self.niri.pointer_visibility = PointerVisibility::Disabled;

            // When setting PointerVisibility::Hidden together with pointer contents changing,
            // we can change straight to nothing to avoid one frame of hover. Notably, this can
            // be triggered through warp-mouse-to-focus combined with hide-when-typing.
            under = PointContents::default();
        }

        self.niri.pointer_contents.clone_from(&under);

        let pointer = &self.niri.seat.get_pointer().unwrap();
        pointer.motion(
            self,
            under.surface,
            &MotionEvent {
                location,
                serial: SERIAL_COUNTER.next_serial(),
                time: InputTime::now(),
            },
        );
        pointer.frame(self);

        self.niri.maybe_activate_pointer_constraint();

        // We do not show the pointer on programmatic or keyboard movement.

        // FIXME: granular
        self.niri.queue_redraw_all();
    }

    /// Moves cursor within the specified rectangle, only adjusting coordinates if needed.
    fn move_cursor_to_rect(&mut self, rect: Rectangle<f64, Logical>, mode: CenterCoords) -> bool {
        let pointer = &self.niri.seat.get_pointer().unwrap();
        let cur_loc = pointer.current_location();
        let x_in_bound = cur_loc.x >= rect.loc.x && cur_loc.x <= rect.loc.x + rect.size.w;
        let y_in_bound = cur_loc.y >= rect.loc.y && cur_loc.y <= rect.loc.y + rect.size.h;

        let p = match mode {
            CenterCoords::Separately => {
                if x_in_bound && y_in_bound {
                    return false;
                } else if y_in_bound {
                    // adjust x
                    Point::from((rect.loc.x + rect.size.w / 2.0, cur_loc.y))
                } else if x_in_bound {
                    // adjust y
                    Point::from((cur_loc.x, rect.loc.y + rect.size.h / 2.0))
                } else {
                    // adjust x and y
                    center_f64(rect)
                }
            }
            CenterCoords::Both => {
                if x_in_bound && y_in_bound {
                    return false;
                } else {
                    // adjust x and y
                    center_f64(rect)
                }
            }
            CenterCoords::BothAlways => center_f64(rect),
        };

        self.move_cursor(p);
        true
    }

    pub fn move_cursor_to_focused_tile(&mut self, mode: CenterCoords) -> bool {
        if !self.niri.keyboard_focus.is_layout() {
            return false;
        }

        if self.niri.tablet_cursor_location.is_some() {
            return false;
        }

        let Some(output) = self.niri.layout.active_output() else {
            return false;
        };
        let monitor = self.niri.layout.monitor_for_output(output).unwrap();

        let mut rv = false;
        let rect = monitor.active_window_visual_rectangle();

        if let Some(rect) = rect {
            let output_geo = self.niri.global_space.output_geometry(output).unwrap();
            let mut rect = rect;
            rect.loc += output_geo.loc.to_f64();
            rv = self.move_cursor_to_rect(rect, mode);
        }

        rv
    }

    pub fn focus_default_monitor(&mut self) {
        // Our default target is the first output in sorted order.
        let Some(mut target) = self.niri.sorted_outputs.first().cloned() else {
            // No outputs are connected.
            return;
        };

        let config = self.niri.config.borrow();
        for config in &config.outputs.0 {
            if !config.focus_at_startup {
                continue;
            }
            if let Some(output) = self.niri.output_by_name_match(&config.name) {
                target = output.clone();
                break;
            }
        }
        drop(config);

        self.niri.layout.focus_output(&target);
        self.move_cursor_to_output(&target);
    }

    /// Focus a specific window, taking care of a potential active output change and cursor
    /// warp.
    pub fn focus_window(&mut self, window: &Window) {
        let active_output = self.niri.layout.active_output().cloned();

        // A window shown in the grid overview is focused like picking its cell there: the grid
        // closes and the window is activated.
        if !self.niri.layout.confirm_grid_selection_for_window(window) {
            self.niri.layout.activate_window(window);
        }

        let new_active = self.niri.layout.active_output().cloned();
        if new_active != active_output {
            if !self.maybe_warp_cursor_to_focus_centered() {
                self.move_cursor_to_output(&new_active.unwrap());
            }
        } else {
            self.maybe_warp_cursor_to_focus();
        }

        // FIXME: granular
        self.niri.queue_redraw_all();
    }

    pub fn confirm_mru(&mut self) {
        if let Some(window) = self.niri.close_mru(MruCloseRequest::Confirm) {
            if self.niri.layout.is_grid_overview_open() {
                let active_output = self.niri.layout.active_output().cloned();
                if self.niri.layout.confirm_grid_selection_for_window(&window) {
                    let new_active = self.niri.layout.active_output().cloned();
                    if new_active != active_output {
                        if let Some(output) = new_active {
                            if !self.maybe_warp_cursor_to_focus_centered() {
                                self.move_cursor_to_output(&output);
                            }
                        }
                    } else {
                        self.maybe_warp_cursor_to_focus();
                    }

                    self.niri.queue_redraw_all();
                    return;
                }

                self.niri.layout.dismiss_grid_overview();
            }

            // focus_window() will warp the cursor to the window only when the keyboard focus is on
            // the layout. However, right now the keyboard focus is still on the MRU (that we had
            // just closed) since it's only updated at the end of the event loop cycle. Force-update
            // the keyboard focus here to make cursor warping work.
            self.update_keyboard_focus();

            self.focus_window(&window);
        }
    }

    pub fn maybe_warp_cursor_to_focus(&mut self) -> bool {
        let focused = match self.niri.config.borrow().input.warp_mouse_to_focus {
            None => return false,
            Some(inner) => match inner.mode {
                None => CenterCoords::Separately,
                Some(WarpMouseToFocusMode::CenterXy) => CenterCoords::Both,
                Some(WarpMouseToFocusMode::CenterXyAlways) => CenterCoords::BothAlways,
            },
        };
        self.move_cursor_to_focused_tile(focused)
    }

    pub fn maybe_warp_cursor_to_focus_centered(&mut self) -> bool {
        let focused = match self.niri.config.borrow().input.warp_mouse_to_focus {
            None => return false,
            Some(inner) => match inner.mode {
                None => CenterCoords::Both,
                Some(WarpMouseToFocusMode::CenterXy) => CenterCoords::Both,
                Some(WarpMouseToFocusMode::CenterXyAlways) => CenterCoords::BothAlways,
            },
        };
        self.move_cursor_to_focused_tile(focused)
    }

    pub fn refresh_pointer_contents(&mut self) {
        // Don't move the mouse pointer while the user is interacting with the tablet, as it causes
        // unwanted jumps for the client.
        if self.niri.tablet_cursor_location.is_some() {
            return;
        }

        let _span = tracy_client::span!("Niri::refresh_pointer_contents");

        let pointer = &self.niri.seat.get_pointer().unwrap();
        let location = pointer.current_location();

        if !self.niri.exit_confirm_dialog.is_open()
            && !self.niri.is_locked()
            && !self.niri.screenshot_ui.is_open()
        {
            // Don't refresh cursor focus during transitions.
            if let Some((output, _)) = self.niri.output_under(location) {
                let monitor = self.niri.layout.monitor_for_output(output).unwrap();
                if monitor.are_transitions_ongoing() {
                    return;
                }
            }
        }

        if !self.update_pointer_contents() {
            return;
        }

        pointer.frame(self);

        // Pointer motion from a surface to nothing triggers a cursor change to default, which
        // means we may need to redraw.

        // FIXME: granular
        self.niri.queue_redraw_all();
    }

    pub fn update_pointer_contents(&mut self) -> bool {
        let _span = tracy_client::span!("Niri::update_pointer_contents");

        let pointer = &self.niri.seat.get_pointer().unwrap();
        let location = pointer.current_location();
        let mut under = match self.niri.pointer_visibility {
            PointerVisibility::Disabled => PointContents::default(),
            _ => self.niri.contents_under(location),
        };

        // We're not changing the global cursor location here, so if the contents did not change,
        // then nothing changed.
        if self.niri.pointer_contents == under {
            return false;
        }

        // Disable the hidden pointer if the contents underneath have changed.
        if !self.niri.pointer_visibility.is_visible() {
            self.niri.pointer_visibility = PointerVisibility::Disabled;

            // When setting PointerVisibility::Hidden together with pointer contents changing,
            // we can change straight to nothing to avoid one frame of hover. Notably, this can
            // be triggered through warp-mouse-to-focus combined with hide-when-typing.
            under = PointContents::default();
            if self.niri.pointer_contents == under {
                return false;
            }
        }

        self.niri.pointer_contents.clone_from(&under);

        pointer.motion(
            self,
            under.surface,
            &MotionEvent {
                location,
                serial: SERIAL_COUNTER.next_serial(),
                time: InputTime::now(),
            },
        );

        self.niri.maybe_activate_pointer_constraint();

        true
    }

    pub fn move_cursor_to_output(&mut self, output: &Output) {
        let geo = self.niri.global_space.output_geometry(output).unwrap();
        self.move_cursor(center(geo).to_f64());
    }

    pub fn refresh_popup_grab(&mut self) {
        if let Some(grab) = &mut self.niri.popup_grab {
            if grab.grab.has_ended() {
                self.niri.popup_grab = None;
            }
        }
    }

    pub fn update_keyboard_focus(&mut self) {
        // Clean up on-demand layer surface focus if necessary.
        if let Some(surface) = &self.niri.layer_shell_on_demand_focus {
            // Still alive and has on-demand interactivity.
            let mut good = surface.alive()
                && surface.cached_state().keyboard_interactivity
                    == wlr_layer::KeyboardInteractivity::OnDemand;

            if let Some(mapped) = self.niri.mapped_layer_surfaces.get(surface) {
                // Check if it moved to the overview backdrop.
                if mapped.place_within_backdrop() {
                    good = false;
                }
            } else {
                // The layer surface is alive but it got unmapped.
                good = false;
            }

            if !good {
                self.niri.layer_shell_on_demand_focus = None;
            }
        }

        // Compute the current focus.
        let focus = if self.niri.exit_confirm_dialog.is_open() {
            KeyboardFocus::ExitConfirmDialog
        } else if self.niri.is_locked() {
            KeyboardFocus::LockScreen {
                surface: self.niri.lock_surface_focus(),
            }
        } else if self.niri.screenshot_ui.is_open() {
            KeyboardFocus::ScreenshotUi
        } else if cfg!(feature = "xdp-gnome-screencast") && self.niri.screen_cast_picker_is_open() {
            #[cfg(feature = "xdp-gnome-screencast")]
            {
                KeyboardFocus::ScreenCastPicker
            }
            #[cfg(not(feature = "xdp-gnome-screencast"))]
            unreachable!()
        } else if self.niri.window_mru_ui.is_open() {
            KeyboardFocus::Mru
        } else if let Some(output) = self.niri.layout.active_output() {
            let mon = self.niri.layout.monitor_for_output(output).unwrap();
            let layers = layer_map_for_output(output);

            // Explicitly check for layer-shell popup grabs here, our keyboard focus will stay on
            // the root layer surface while it has grabs.
            let layer_grab = self.niri.popup_grab.as_ref().and_then(|g| {
                layers
                    .layer_for_surface(&g.root, WindowSurfaceType::TOPLEVEL)
                    .and_then(|l| l.can_receive_keyboard_focus().then(|| (&g.root, l.layer())))
            });
            let grab_on_layer = |layer: Layer| {
                layer_grab
                    .and_then(move |(s, l)| if l == layer { Some(s.clone()) } else { None })
                    .map(|surface| KeyboardFocus::LayerShell { surface })
            };

            let layout_focus = || {
                self.niri
                    .layout
                    .focus()
                    .map(|win| win.toplevel().wl_surface().clone())
                    .map(|surface| KeyboardFocus::Layout {
                        surface: Some(surface),
                    })
            };

            let excl_focus_on_layer = |layer| {
                layers.layers_on(layer).rev().find_map(|surface| {
                    if surface.cached_state().keyboard_interactivity
                        != wlr_layer::KeyboardInteractivity::Exclusive
                    {
                        return None;
                    }

                    let mapped = self.niri.mapped_layer_surfaces.get(surface)?;
                    if mapped.place_within_backdrop() {
                        return None;
                    }

                    let surface = surface.wl_surface().clone();
                    Some(KeyboardFocus::LayerShell { surface })
                })
            };

            let on_d_focus_on_layer = |layer| {
                layers.layers_on(layer).rev().find_map(|surface| {
                    let is_on_demand_surface =
                        Some(surface) == self.niri.layer_shell_on_demand_focus.as_ref();
                    is_on_demand_surface
                        .then(|| surface.wl_surface().clone())
                        .map(|surface| KeyboardFocus::LayerShell { surface })
                })
            };

            // Prefer exclusive focus on a layer, then check on-demand focus.
            let focus_on_layer =
                |layer| excl_focus_on_layer(layer).or_else(|| on_d_focus_on_layer(layer));

            let is_overview_open = self.niri.layout.is_overview_open();

            let mut surface = grab_on_layer(Layer::Overlay);

            if mon.render_above_top_layer() {
                surface = surface.or_else(|| focus_on_layer(Layer::Overlay));
                surface = surface.or_else(layout_focus);
                surface = surface.or_else(|| focus_on_layer(Layer::Background));
            } else {
                surface = surface.or_else(|| grab_on_layer(Layer::Top));

                if !is_overview_open {
                    surface = surface.or_else(|| grab_on_layer(Layer::Bottom));
                    surface = surface.or_else(|| grab_on_layer(Layer::Background));
                }

                surface = surface.or_else(|| focus_on_layer(Layer::Overlay));
                surface = surface.or_else(|| focus_on_layer(Layer::Top));

                if is_overview_open {
                    surface = Some(surface.unwrap_or(KeyboardFocus::Overview));
                }

                surface = surface.or_else(|| on_d_focus_on_layer(Layer::Bottom));
                surface = surface.or_else(|| on_d_focus_on_layer(Layer::Background));
                surface = surface.or_else(layout_focus);

                // Bottom and background layers can only receive exclusive focus when there are no
                // layout windows.
                surface = surface.or_else(|| excl_focus_on_layer(Layer::Bottom));
                surface = surface.or_else(|| excl_focus_on_layer(Layer::Background));
            }

            surface.unwrap_or(KeyboardFocus::Layout { surface: None })
        } else {
            KeyboardFocus::Layout { surface: None }
        };

        let keyboard = self.niri.seat.get_keyboard().unwrap();
        if self.niri.keyboard_focus != focus {
            trace!(
                "keyboard focus changed from {:?} to {:?}",
                self.niri.keyboard_focus,
                focus
            );

            // Tell the windows their new focus state for window rule purposes.
            if let KeyboardFocus::Layout {
                surface: Some(surface),
            } = &self.niri.keyboard_focus
            {
                if let Some((mapped, _)) = self.niri.layout.find_window_and_output_mut(surface) {
                    mapped.set_is_focused(false);
                }
            }
            if let KeyboardFocus::Layout {
                surface: Some(surface),
            } = &focus
            {
                if let Some((mapped, _)) = self.niri.layout.find_window_and_output_mut(surface) {
                    mapped.set_is_focused(true);

                    // If `mapped` does not have a focus timestamp, then the window is newly
                    // created/mapped and a timestamp is unconditionally created.
                    //
                    // If `mapped` already has a timestamp only update it after the focus lock-in
                    // period has gone by without the focus having elsewhere.
                    let stamp = get_monotonic_time();

                    let debounce = self.niri.config.borrow().recent_windows.debounce_ms;
                    let debounce = Duration::from_millis(u64::from(debounce));

                    if mapped.get_focus_timestamp().is_none() || debounce.is_zero() {
                        mapped.set_focus_timestamp(stamp);
                    } else {
                        let timer = Timer::from_duration(debounce);

                        let focus_token = self
                            .niri
                            .event_loop
                            .insert_source(timer, move |_, _, state| {
                                state.niri.mru_apply_keyboard_commit();
                                TimeoutAction::Drop
                            })
                            .unwrap();
                        if let Some(PendingMruCommit { token, .. }) =
                            self.niri.pending_mru_commit.replace(PendingMruCommit {
                                id: mapped.id(),
                                token: focus_token,
                                stamp,
                            })
                        {
                            self.niri.event_loop.remove(token);
                        }
                    }
                }
            }

            if let Some(grab) = self.niri.popup_grab.as_mut() {
                if grab.has_keyboard_grab && Some(&grab.root) != focus.surface() {
                    trace!(
                        "grab root {:?} is not the new focus {:?}, ungrabbing",
                        grab.root,
                        focus
                    );

                    grab.grab.ungrab(PopupUngrabStrategy::All);
                    keyboard.unset_grab(self);
                    self.niri.seat.get_pointer().unwrap().unset_grab(
                        self,
                        SERIAL_COUNTER.next_serial(),
                        InputTime::now(),
                    );
                    self.niri.popup_grab = None;
                }
            }

            if self.niri.config.borrow().input.keyboard.track_layout == TrackLayout::Window {
                let current_layout = keyboard.with_xkb_state(self, |context| {
                    let xkb = context.xkb().lock().unwrap();
                    xkb.active_layout()
                });

                let mut new_layout = current_layout;
                // Store the currently active layout for the surface.
                if let Some(current_focus) = self.niri.keyboard_focus.surface() {
                    with_states(current_focus, |data| {
                        let cell = data
                            .data_map
                            .get_or_insert::<Cell<KeyboardLayout>, _>(Cell::default);
                        cell.set(current_layout);
                    });
                }

                if let Some(focus) = focus.surface() {
                    new_layout = with_states(focus, |data| {
                        let cell = data.data_map.get_or_insert::<Cell<KeyboardLayout>, _>(|| {
                            // The default layout is effectively the first layout in the
                            // keymap, so use it for new windows.
                            Cell::new(KeyboardLayout::default())
                        });
                        cell.get()
                    });
                }
                if new_layout != current_layout && focus.surface().is_some() {
                    keyboard.set_focus(self, None, SERIAL_COUNTER.next_serial());
                    keyboard.with_xkb_state(self, |mut context| {
                        context.set_layout(new_layout);
                    });
                }
            }

            self.niri.keyboard_focus.clone_from(&focus);
            #[cfg(feature = "agent")]
            let agent_focus = focus.surface().cloned();
            keyboard.set_focus(self, focus.into_surface(), SERIAL_COUNTER.next_serial());
            #[cfg(feature = "agent")]
            self.agent_on_user_focus(agent_focus.as_ref());

            // FIXME: can be more granular.
            self.niri.queue_redraw_all();
        }
    }

    /// Loads the xkb keymap from a file config setting.
    fn set_xkb_file_content(&mut self, keymap: String) -> anyhow::Result<()> {
        let keyboard = self.niri.seat.get_keyboard().unwrap();
        let restore = self.keyboard_state_to_restore();

        keyboard
            .set_keymap_from_string(self, keymap)
            .context("failed to set keymap")?;
        self.niri.virtual_keyboard_keymap = None;
        self.niri.configured_keymap = None;
        self.restore_keyboard_state(restore);

        Ok(())
    }

    fn load_xkb_file(&mut self) {
        let xkb_file = self.niri.config.borrow().input.keyboard.xkb.file.clone();
        if let Some(XkbFile(Some(keymap))) = xkb_file {
            if let Err(err) = self.set_xkb_file_content(keymap) {
                warn!("error loading xkb_file: {err:?}");
            }
        }
    }

    pub fn set_xkb_config(&mut self, xkb: XkbConfig) {
        let keyboard = self.niri.seat.get_keyboard().unwrap();
        let restore = self.keyboard_state_to_restore();
        if let Err(err) = keyboard.set_xkb_config(self, xkb) {
            warn!("error updating xkb config: {err:?}");
            return;
        }
        self.niri.virtual_keyboard_keymap = None;
        self.niri.configured_keymap = None;
        self.restore_keyboard_state(restore);
    }

    /// Returns the keyboard state to restore after replacing the seat's keymap (which resets it).
    ///
    /// When switching back from a virtual keyboard's keymap, this is the state from before it was
    /// activated. Otherwise, only Num Lock is carried over.
    pub fn keyboard_state_to_restore(&self) -> SavedKeyboardState {
        match &self.niri.virtual_keyboard_keymap {
            Some(active) => active.saved,
            None => {
                let keyboard = self.niri.seat.get_keyboard().unwrap();
                SavedKeyboardState {
                    num_lock: Some(keyboard.modifier_state().num_lock),
                    ..Default::default()
                }
            }
        }
    }

    /// Returns the current keyboard state that gets reset by replacing the seat's keymap.
    pub fn current_keyboard_state(&mut self) -> SavedKeyboardState {
        let keyboard = self.niri.seat.get_keyboard().unwrap();
        let mods = keyboard.modifier_state();
        let layout = keyboard.with_xkb_state(self, |context| {
            context.xkb().lock().unwrap().active_layout()
        });
        SavedKeyboardState {
            layout: Some(layout),
            caps_lock: Some(mods.caps_lock),
            num_lock: Some(mods.num_lock),
        }
    }

    pub fn restore_keyboard_state(&mut self, state: SavedKeyboardState) {
        let keyboard = self.niri.seat.get_keyboard().unwrap();

        let mut mods = keyboard.modifier_state();
        let mut mods_changed = false;
        if let Some(caps_lock) = state.caps_lock {
            if mods.caps_lock != caps_lock {
                mods.caps_lock = caps_lock;
                mods_changed = true;
            }
        }
        if let Some(num_lock) = state.num_lock {
            if mods.num_lock != num_lock {
                mods.num_lock = num_lock;
                mods_changed = true;
            }
        }
        if mods_changed {
            keyboard.set_modifier_state(mods);
            // set_modifier_state() doesn't update the LED state of physical keyboards.
            self.update_keyboard_leds(keyboard.led_state());
            // set_modifier_state() doesn't tell the focused client on its own.
            keyboard.advertise_modifier_state(self);
        }

        // set_modifier_state() can reset the layout, so restore it afterwards.
        if let Some(layout) = state.layout {
            keyboard.with_xkb_state(self, |mut context| {
                let (exists, current) = {
                    let xkb = context.xkb().lock().unwrap();
                    (xkb.layouts().any(|l| l == layout), xkb.active_layout())
                };
                if exists && current != layout {
                    context.set_layout(layout);
                }
            });
        }
    }

    pub fn update_keyboard_leds(&mut self, led_state: LedState) {
        let keyboards = self
            .niri
            .devices
            .iter()
            .filter(|device| device.has_capability(input::DeviceCapability::Keyboard))
            .cloned();

        for mut keyboard in keyboards {
            keyboard.led_update(led_state.into());
        }
    }

    /// Loads the configured keymap (xkb file, xkb config, or locale1's) onto the seat, replacing a
    /// virtual keyboard's if there is one.
    pub fn load_configured_keymap(&mut self) {
        let mut xkb = self.niri.config.borrow().input.keyboard.xkb.clone();
        let mut set_xkb_config = true;

        if let Some(XkbFile(Some(keymap))) = xkb.file.take() {
            if let Err(err) = self.set_xkb_file_content(keymap) {
                warn!("error loading xkb_file: {err:?}");
            } else {
                set_xkb_config = false;
            }
        }

        if set_xkb_config {
            // If xkb is unset in the niri config, use settings from locale1.
            if xkb == Xkb::default() {
                trace!("using xkb from locale1");
                xkb = self.niri.xkb_from_locale1.clone().unwrap_or_default();
            }

            self.set_xkb_config(xkb.to_xkb_config());
        }

        self.ipc_keyboard_layouts_changed();
    }

    pub fn reload_config(&mut self, config: Result<Config, ()>) {
        let _span = tracy_client::span!("State::reload_config");

        let mut config = match config {
            Ok(config) => config,
            Err(()) => {
                self.niri.config_error_notification.show();
                self.niri.queue_redraw_all();

                #[cfg(feature = "dbus")]
                self.niri.a11y_announce_config_error();

                return;
            }
        };

        self.niri.config_error_notification.hide();

        // Find & orphan removed named workspaces.
        let mut removed_workspaces: Vec<String> = vec![];
        for ws in &self.niri.config.borrow().workspaces {
            if !config.workspaces.iter().any(|w| w.name == ws.name) {
                removed_workspaces.push(ws.name.0.clone());
            }
        }
        for name in removed_workspaces {
            self.niri.layout.unname_workspace(&name);
        }

        self.niri.layout.update_config(&config);
        for mapped in self.niri.mapped_layer_surfaces.values_mut() {
            mapped.update_config(&config);
        }

        // Create new named workspaces.
        for ws_config in &config.workspaces {
            self.niri.layout.ensure_named_workspace(ws_config);
        }

        let rate = 1.0 / config.animations.slowdown.max(0.001);
        self.niri.clock.set_rate(rate);
        self.niri
            .clock
            .set_complete_instantly(config.animations.off);

        *CHILD_ENV.write().unwrap() = mem::take(&mut config.environment);

        let mut reload_xkb = false;
        let mut libinput_config_changed = false;
        let mut output_config_changed = false;
        let mut preserved_output_config = None;
        let mut window_rules_changed = false;
        let mut layer_rules_changed = false;
        let mut shaders_changed = false;
        let mut cursor_inactivity_timeout_changed = false;
        let mut recent_windows_changed = false;
        let mut xwls_changed = false;
        let mut old_config = self.niri.config.borrow_mut();

        // Reload the cursor.
        if config.cursor != old_config.cursor {
            self.niri
                .cursor_manager
                .reload(&config.cursor.xcursor_theme, config.cursor.xcursor_size);
            self.niri.cursor_texture_cache.clear();
        }

        if config.debug.nested_show_host_cursor != old_config.debug.nested_show_host_cursor {
            self.backend
                .set_host_cursor_visible(config.debug.nested_show_host_cursor);
        }

        // We need &mut self to reload the xkb config, so just store it here.
        if config.input.keyboard.xkb != old_config.input.keyboard.xkb {
            reload_xkb = true;
        }

        // Reload the repeat info.
        if config.input.keyboard.repeat_rate != old_config.input.keyboard.repeat_rate
            || config.input.keyboard.repeat_delay != old_config.input.keyboard.repeat_delay
        {
            let keyboard = self.niri.seat.get_keyboard().unwrap();
            keyboard.change_repeat_info(
                config.input.keyboard.repeat_rate.into(),
                config.input.keyboard.repeat_delay.into(),
            );
        }

        if config.input.touchpad != old_config.input.touchpad
            || config.input.mouse != old_config.input.mouse
            || config.input.trackball != old_config.input.trackball
            || config.input.trackpoint != old_config.input.trackpoint
            || config.input.tablet != old_config.input.tablet
            || config.input.touch != old_config.input.touch
        {
            libinput_config_changed = true;
        }

        let ignored_nodes_changed =
            config.debug.ignored_drm_devices != old_config.debug.ignored_drm_devices;

        if config.outputs != self.niri.config_file_output_config {
            output_config_changed = true;
            self.niri
                .config_file_output_config
                .clone_from(&config.outputs);
        } else {
            // Output config did not change from the last disk load, so we need to preserve the
            // transient changes.
            preserved_output_config = Some(mem::take(&mut old_config.outputs));
        }

        let binds_changed = config.binds != old_config.binds;
        let new_mod_key = self.backend.mod_key(&config);
        let mut hotkey_overlay_changed =
            config.hotkey_overlay.hide_not_bound != old_config.hotkey_overlay.hide_not_bound;
        if new_mod_key != self.backend.mod_key(&old_config) || binds_changed {
            hotkey_overlay_changed = true;
            self.niri.mods_with_mouse_binds = mods_with_mouse_binds(new_mod_key, &config.binds);
            self.niri.mods_with_horizontal_wheel_binds =
                mods_with_horizontal_wheel_binds(new_mod_key, &config.binds);
            self.niri.mods_with_vertical_wheel_binds =
                mods_with_vertical_wheel_binds(new_mod_key, &config.binds);
            self.niri.mods_with_tablet_stylus_binds =
                mods_with_tablet_stylus_binds(new_mod_key, &config.binds);
            self.niri.mods_with_finger_scroll_binds =
                mods_with_finger_scroll_binds(new_mod_key, &config.binds);
        }
        if hotkey_overlay_changed {
            self.niri
                .hotkey_overlay
                .on_hotkey_config_updated(new_mod_key);
        }

        if config.window_rules != old_config.window_rules {
            window_rules_changed = true;
        }

        if config.layer_rules != old_config.layer_rules {
            layer_rules_changed = true;
        }

        if config.animations.window_resize.custom_shader
            != old_config.animations.window_resize.custom_shader
        {
            let src = config.animations.window_resize.custom_shader.as_deref();
            self.backend.with_primary_renderer(|renderer| {
                shaders::set_custom_resize_program(renderer, src);
            });
            shaders_changed = true;
        }

        if config.animations.window_close.custom_shader
            != old_config.animations.window_close.custom_shader
        {
            let src = config.animations.window_close.custom_shader.as_deref();
            self.backend.with_primary_renderer(|renderer| {
                shaders::set_custom_close_program(renderer, src);
            });
            shaders_changed = true;
        }

        if config.animations.window_open.custom_shader
            != old_config.animations.window_open.custom_shader
        {
            let src = config.animations.window_open.custom_shader.as_deref();
            self.backend.with_primary_renderer(|renderer| {
                shaders::set_custom_open_program(renderer, src);
            });
            shaders_changed = true;
        }

        if config.cursor.hide_after_inactive_ms != old_config.cursor.hide_after_inactive_ms {
            cursor_inactivity_timeout_changed = true;
        }

        if config.debug.keep_laptop_panel_on_when_lid_is_closed
            != old_config.debug.keep_laptop_panel_on_when_lid_is_closed
        {
            output_config_changed = true;
        }

        if config.debug.ignored_drm_devices != old_config.debug.ignored_drm_devices {
            output_config_changed = true;
        }

        // FIXME: move backdrop rendering into layout::Monitor, then this will become unnecessary.
        if config.overview.backdrop_color != old_config.overview.backdrop_color {
            output_config_changed = true;
        }
        if config.layout.background_color != old_config.layout.background_color {
            output_config_changed = true;
        }

        if config.recent_windows != old_config.recent_windows {
            recent_windows_changed = true;
        }

        if config.xwayland_satellite != old_config.xwayland_satellite {
            xwls_changed = true;
        }

        let old_magnifier_off = old_config.magnifier.off;
        let old_magnifier_zoom = old_config.magnifier.zoom_factor;
        let old_shake_off = old_config
            .cursor
            .shake_to_enlarge
            .as_ref()
            .is_none_or(|s| s.off);

        let new_magnifier_off = config.magnifier.off;
        let new_magnifier_zoom = config.magnifier.zoom_factor;
        let new_shake_off = config
            .cursor
            .shake_to_enlarge
            .as_ref()
            .is_none_or(|s| s.off);

        *old_config = config;

        if let Some(outputs) = preserved_output_config {
            old_config.outputs = outputs;
        }

        // Release the borrow.
        drop(old_config);

        self.niri.reconcile_magnifier_config(
            old_magnifier_off,
            old_magnifier_zoom,
            new_magnifier_off,
            new_magnifier_zoom,
        );
        self.niri
            .reconcile_shake_config(old_shake_off, new_shake_off);

        // Now with a &mut self we can reload the xkb config.
        if reload_xkb {
            self.load_configured_keymap();
        }

        if libinput_config_changed {
            let config = self.niri.config.borrow();
            for mut device in self.niri.devices.iter().cloned() {
                apply_libinput_settings(
                    &config.input,
                    &mut device,
                    self.niri.touchpad_disabled_by_toggle,
                );
            }
        }

        if ignored_nodes_changed {
            self.backend.update_ignored_nodes_config(&mut self.niri);
        }

        if output_config_changed {
            self.reload_output_config();
        }

        if window_rules_changed {
            self.niri.recompute_window_rules();
        }

        if layer_rules_changed {
            self.niri.recompute_layer_rules();
        }

        if shaders_changed {
            self.niri.update_shaders();
        }

        if cursor_inactivity_timeout_changed {
            // Force reset due to timeout change.
            self.niri.pointer_inactivity_timer_got_reset = false;
            self.niri.reset_pointer_inactivity_timer();
        }

        if binds_changed {
            self.niri.window_mru_ui.update_binds();
        }

        if recent_windows_changed {
            self.niri.window_mru_ui.update_config();
        }

        if xwls_changed {
            // If xwl-s was previously working and is now off, we don't try to kill it or stop
            // watching the sockets, for simplicity's sake.
            let was_working = self.niri.satellite.is_some();

            // Try to start, or restart in case the user corrected the path or something.
            xwayland::satellite::setup(self);

            let config = self.niri.config.borrow();
            let display_name = (!config.xwayland_satellite.off)
                .then_some(self.niri.satellite.as_ref())
                .flatten()
                .map(|satellite| satellite.display_name().to_owned());

            if let Some(name) = &display_name {
                if !was_working {
                    info!("listening on X11 socket: {name}");
                }
            }

            // This won't change the systemd environment, but oh well.
            *CHILD_DISPLAY.write().unwrap() = display_name;
        }

        // Can't really update xdg-decoration settings since we have to hide the globals for CSD
        // due to the SDL2 bug... I don't imagine clients are prepared for the xdg-decoration
        // global suddenly appearing? Either way, right now it's live-reloaded in a sense that new
        // clients will use the new xdg-decoration setting.

        self.niri.queue_redraw_all();
    }

    pub fn reload_output_config(&mut self) {
        let mut resized_outputs = vec![];
        let mut recolored_outputs = vec![];

        for output in self.niri.global_space.outputs() {
            let name = output.user_data().get::<OutputName>().unwrap();
            let full_config = self.niri.config.borrow_mut();
            let config = full_config.outputs.find(name);

            let scale = config
                .and_then(|c| c.scale)
                .map(|s| s.0)
                .or_else(|| winit_scale(output))
                .unwrap_or_else(|| {
                    let size_mm = output.physical_properties().size;
                    let resolution = output.current_mode().unwrap().size;
                    guess_monitor_scale(size_mm, resolution)
                });
            let scale = closest_representable_scale(scale.clamp(0.1, 10.));

            let mut transform = panel_orientation(output)
                + config
                    .map(|c| ipc_transform_to_smithay(c.transform))
                    .unwrap_or(Transform::Normal);
            // FIXME: fix winit damage on other transforms.
            if name.connector == "winit" {
                transform = Transform::Flipped180;
            }

            if output.current_scale().fractional_scale() != scale
                || output.current_transform() != transform
            {
                output.change_current_state(
                    None,
                    Some(transform),
                    Some(output::Scale::Fractional(scale)),
                    None,
                );
                self.niri.ipc_outputs_changed = true;
                resized_outputs.push(output.clone());
            }

            let mut backdrop_color = config
                .and_then(|c| c.backdrop_color)
                .unwrap_or(full_config.overview.backdrop_color)
                .to_array_unpremul();
            backdrop_color[3] = 1.;
            let backdrop_color = Color32F::from(backdrop_color);

            if let Some(state) = self.niri.output_state.get_mut(output) {
                if state.backdrop_buffer.color() != backdrop_color {
                    state.backdrop_buffer.set_color(backdrop_color);
                    recolored_outputs.push(output.clone());
                }
            }

            for mon in self.niri.layout.monitors_mut() {
                if mon.output() != output {
                    continue;
                }

                let mut layout_config = config.and_then(|c| c.layout.clone());
                // Support the deprecated non-layout background-color key.
                if let Some(layout) = &mut layout_config {
                    if layout.background_color.is_none() {
                        layout.background_color = config.and_then(|c| c.background_color);
                    }
                }

                if mon.update_layout_config(layout_config) {
                    // Also redraw these; if anything, the background color could've changed.
                    recolored_outputs.push(output.clone());
                }
                break;
            }
        }

        for output in resized_outputs {
            self.niri.output_resized(&output);
        }

        for output in recolored_outputs {
            self.niri.queue_redraw(&output);
        }

        self.backend.on_output_config_changed(&mut self.niri);

        self.niri.reposition_outputs(None);

        if let Some(touch) = self.niri.seat.get_touch() {
            touch.cancel(self);
        }

        let config = self.niri.config.borrow().outputs.clone();
        self.niri.output_management_state.on_config_changed(config);
    }

    pub fn modify_output_config<F>(&mut self, name: &str, fun: F)
    where
        F: FnOnce(&mut niri_config::Output),
    {
        // Try hard to find the output config section corresponding to the output set by the
        // user. Since if we add a new section and some existing section also matches the
        // output, then our new section won't do anything.
        let temp;
        let match_name = if let Some(output) = self.niri.output_by_name_match(name) {
            output.user_data().get::<OutputName>().unwrap()
        } else if let Some(output_name) = self
            .backend
            .tty_checked()
            .and_then(|tty| tty.disconnected_connector_name_by_name_match(name))
        {
            temp = output_name;
            &temp
        } else {
            // Even if name is "make model serial", matching will work fine this way.
            temp = OutputName {
                connector: name.to_owned(),
                make: None,
                model: None,
                serial: None,
            };
            &temp
        };

        let mut config = self.niri.config.borrow_mut();
        let config = if let Some(config) = config.outputs.find_mut(match_name) {
            config
        } else {
            config.outputs.0.push(niri_config::Output {
                // Save name as set by the user.
                name: String::from(name),
                ..Default::default()
            });
            config.outputs.0.last_mut().unwrap()
        };

        fun(config);
    }

    pub fn apply_transient_output_config(&mut self, name: &str, action: niri_ipc::OutputAction) {
        self.modify_output_config(name, move |config| match action {
            niri_ipc::OutputAction::Off => config.off = true,
            niri_ipc::OutputAction::On => config.off = false,
            niri_ipc::OutputAction::Mode { mode } => {
                config.mode = match mode {
                    niri_ipc::ModeToSet::Automatic => None,
                    niri_ipc::ModeToSet::Specific(mode) => Some(niri_config::output::Mode {
                        custom: false,
                        mode,
                    }),
                };
                config.modeline = None;
            }
            niri_ipc::OutputAction::CustomMode { mode } => {
                config.mode = Some(niri_config::output::Mode { custom: true, mode });
                config.modeline = None;
            }
            niri_ipc::OutputAction::Modeline {
                clock,
                hdisplay,
                hsync_start,
                hsync_end,
                htotal,
                vdisplay,
                vsync_start,
                vsync_end,
                vtotal,
                hsync_polarity,
                vsync_polarity,
            } => {
                // Do not reset config.mode to None since it's used as a fallback.
                config.modeline = Some(niri_config::output::Modeline {
                    clock,
                    hdisplay,
                    hsync_start,
                    hsync_end,
                    htotal,
                    vdisplay,
                    vsync_start,
                    vsync_end,
                    vtotal,
                    hsync_polarity,
                    vsync_polarity,
                })
            }
            niri_ipc::OutputAction::Scale { scale } => {
                config.scale = match scale {
                    niri_ipc::ScaleToSet::Automatic => None,
                    niri_ipc::ScaleToSet::Specific(scale) => Some(FloatOrInt(scale)),
                }
            }
            niri_ipc::OutputAction::Transform { transform } => config.transform = transform,
            niri_ipc::OutputAction::Position { position } => {
                config.position = match position {
                    niri_ipc::PositionToSet::Automatic => None,
                    niri_ipc::PositionToSet::Specific(position) => Some(niri_config::Position {
                        x: position.x,
                        y: position.y,
                    }),
                }
            }
            niri_ipc::OutputAction::Vrr { vrr } => {
                config.variable_refresh_rate = if vrr.vrr {
                    Some(niri_config::Vrr {
                        on_demand: vrr.on_demand,
                    })
                } else {
                    None
                }
            }
            niri_ipc::OutputAction::MaxBpc { max_bpc } => config.max_bpc = Some(MaxBpc(max_bpc)),
        });

        self.reload_output_config();
    }

    pub fn refresh_ipc_outputs(&mut self) {
        if !self.niri.ipc_outputs_changed {
            return;
        }
        self.niri.ipc_outputs_changed = false;

        let _span = tracy_client::span!("State::refresh_ipc_outputs");

        for ipc_output in self.backend.ipc_outputs().lock().unwrap().values_mut() {
            let logical = self
                .niri
                .global_space
                .outputs()
                .find(|output| output.name() == ipc_output.name)
                .map(logical_output);
            ipc_output.logical = logical;
        }

        #[cfg(feature = "dbus")]
        self.niri.on_ipc_outputs_changed();

        let new_config = self.backend.ipc_outputs().lock().unwrap().clone();
        self.niri.output_management_state.notify_changes(new_config);
    }

    pub fn open_screenshot_ui(&mut self, show_pointer: bool, path: Option<String>) {
        self.open_screenshot_ui_with_reply(show_pointer, path, None);
    }

    #[cfg(feature = "xdp-gnome-screencast")]
    pub fn open_screen_cast_picker(
        &mut self,
        request: crate::dbus::niri_portal_screen_cast::PickSourcesRequest,
    ) {
        use crate::utils::with_toplevel_role;

        if self.niri.is_locked()
            || self.niri.screenshot_ui.is_open()
            || self.niri.screen_cast_picker.is_visible()
            || self.niri.window_mru_ui.is_open()
            || self.niri.exit_confirm_dialog.is_open()
        {
            request.fail("cannot open screen cast picker right now");
            return;
        }

        let output = self
            .niri
            .output_under_cursor()
            .or_else(|| self.niri.layout.active_output().cloned());
        let Some(output) = output else {
            request.fail("no output is available for the screen cast picker");
            return;
        };

        let displays = self
            .niri
            .global_space
            .outputs()
            .map(|output| {
                let name = output.name();
                let subtitle = output.current_mode().map(|mode| {
                    let size = output.current_transform().transform_size(mode.size);
                    format!("{} × {}", size.w, size.h)
                });
                PickerCandidate::monitor(name.clone(), name, subtitle)
            })
            .collect();
        let windows = self
            .niri
            .layout
            .windows()
            .map(|(_, mapped)| {
                let (title, app_id) = with_toplevel_role(mapped.toplevel(), |role| {
                    (role.title.clone(), role.app_id.clone())
                });
                PickerCandidate::window(mapped.id().get(), title, app_id)
            })
            .collect();

        if self
            .niri
            .screen_cast_picker
            .open(request, output, displays, windows)
        {
            self.niri.seat.get_pointer().unwrap().unset_grab(
                self,
                SERIAL_COUNTER.next_serial(),
                InputTime::now(),
            );
            if let Some(touch) = self.niri.seat.get_touch() {
                touch.unset_grab(self);
            }
            self.niri.queue_redraw_all();
            self.update_keyboard_focus();
        }
    }

    #[cfg(feature = "xdp-gnome-screencast")]
    pub fn cancel_screen_cast_picker(&mut self) {
        if self.niri.screen_cast_picker.cancel() {
            self.niri.queue_redraw_all();
            self.update_keyboard_focus();
        }
    }

    #[cfg(feature = "xdp-gnome-screencast")]
    pub fn confirm_screen_cast_picker(&mut self) {
        if self.niri.screen_cast_picker.confirm() {
            self.niri.queue_redraw_all();
            self.update_keyboard_focus();
        }
    }

    pub fn open_screenshot_ui_with_reply(
        &mut self,
        show_pointer: bool,
        path: Option<String>,
        ipc_reply: Option<ScreenshotReplySender>,
    ) {
        self.open_screenshot_ui_with_replies(show_pointer, path, ipc_reply, None, None);
    }

    fn open_screenshot_ui_with_replies(
        &mut self,
        show_pointer: bool,
        path: Option<String>,
        ipc_reply: Option<ScreenshotReplySender>,
        path_reply: Option<ScreenshotPathReplySender>,
        selection_reply: Option<ScreenshotSelectionReplySender>,
    ) {
        let send_error = |message: &str| {
            if let Some(reply) = &ipc_reply {
                let _ = reply.try_send(Err(String::from(message)));
            }
            if let Some(reply) = &path_reply {
                let _ = reply.try_send(Err(ScreenshotPortalError::Failed(String::from(message))));
            }
            if let Some(reply) = &selection_reply {
                let _ = reply.try_send(Err(ScreenshotPortalError::Failed(String::from(message))));
            }
        };

        if self.niri.is_locked()
            || self.niri.screenshot_ui.is_open()
            || self.niri.screen_cast_picker_is_visible()
        {
            send_error("cannot open screenshot UI right now");
            return;
        }

        let default_output = self
            .niri
            .output_under_cursor()
            .or_else(|| self.niri.layout.active_output().cloned());
        let Some(default_output) = default_output else {
            send_error("no output available for screenshot");
            return;
        };

        self.niri.update_render_elements(None);

        let Some(screenshots) = self
            .backend
            .with_primary_renderer(|renderer| self.niri.capture_screenshots(renderer).collect())
        else {
            send_error("primary renderer is not available");
            return;
        };

        // Now that we captured the screenshots, clear grabs.
        self.cancel_pointing_grabs();

        let ipc_reply_on_failure = ipc_reply.clone();
        let path_reply_on_failure = path_reply.clone();
        let selection_reply_on_failure = selection_reply.clone();
        let opened = self
            .backend
            .with_primary_renderer(|renderer| {
                self.niri.screenshot_ui.open(
                    renderer,
                    screenshots,
                    default_output,
                    show_pointer,
                    path,
                    ipc_reply,
                    path_reply,
                    selection_reply,
                )
            })
            .unwrap_or(false);
        if !opened {
            if let Some(reply) = ipc_reply_on_failure {
                let _ = reply.try_send(Err(String::from("error opening screenshot UI")));
            }
            if let Some(reply) = path_reply_on_failure {
                let _ = reply.try_send(Err(ScreenshotPortalError::Failed(String::from(
                    "error opening screenshot UI",
                ))));
            }
            if let Some(reply) = selection_reply_on_failure {
                let _ = reply.try_send(Err(ScreenshotPortalError::Failed(String::from(
                    "error opening screenshot UI",
                ))));
            }
            return;
        }

        self.niri
            .cursor_manager
            .set_cursor_image(CursorImageStatus::Named(CursorIcon::Crosshair));
        self.niri.queue_redraw_all();
    }

    /// Cancel pointing device grabs like drag-and-drop, etc.
    pub fn cancel_pointing_grabs(&mut self) {
        let time = InputTime::now();
        self.niri
            .seat
            .get_pointer()
            .unwrap()
            .unset_grab(self, SERIAL_COUNTER.next_serial(), time);
        if let Some(touch) = self.niri.seat.get_touch() {
            touch.unset_grab(self);
        }

        for tool in self.niri.seat.tablet_seat().get_tools().into_values() {
            tool.unset_grab(self, SERIAL_COUNTER.next_serial(), time);
        }
    }

    pub fn handle_pick_color(
        &mut self,
        tx: async_channel::Sender<Option<niri_ipc::PickedColor>>,
        copy_to_clipboard: bool,
    ) {
        if self.niri.is_locked()
            || self.niri.screenshot_ui.is_open()
            || self.niri.pick_color_ui.is_open()
            || self.niri.screen_cast_picker_is_visible()
        {
            let _ = tx.try_send(None);
            return;
        }

        self.niri.pick_color_ui.open();

        let pointer = self.niri.seat.get_pointer().unwrap();
        let location = pointer.current_location();
        let start_data = PointerGrabStartData {
            focus: None,
            button: 0,
            location,
        };
        let grab = PickColorGrab::new(start_data, copy_to_clipboard);
        pointer.set_grab(self, grab, SERIAL_COUNTER.next_serial(), Focus::Keep);
        self.niri.pick_color = Some(tx);
        // The magnifier replaces the cursor.
        self.niri
            .cursor_manager
            .set_cursor_image(CursorImageStatus::Hidden);
        // The grab takes the pointer focus away here, unless a button is still held from the
        // click that opened the picker: that client must get its release first.
        let under = self.niri.contents_under(location);
        pointer.motion(
            self,
            under.surface,
            &MotionEvent {
                location,
                serial: SERIAL_COUNTER.next_serial(),
                time: InputTime::now(),
            },
        );
        self.update_pick_color_magnifier(location);
        self.niri.queue_redraw_all();
    }

    /// Captures the screen around the pointer and updates the color picker magnifier.
    ///
    /// Renders, which may lock the pointer: never call this from inside a pointer grab, use
    /// `PickColorUi::request_capture()` there.
    pub fn update_pick_color_magnifier(&mut self, location: Point<f64, Logical>) {
        if !self.niri.pick_color_ui.is_open() {
            return;
        }

        let Some((output, pos)) = self
            .niri
            .output_under(location)
            .map(|(output, pos)| (output.clone(), pos))
        else {
            if self.niri.pick_color_ui.clear() {
                self.niri.queue_redraw_all();
            }
            return;
        };

        let scale = output.current_scale().fractional_scale();
        let output_size = output
            .current_transform()
            .transform_size(output.current_mode().unwrap().size);
        let half = self.niri.pick_color_ui.capture_half(scale);
        let center = clamp_to_output(pos.to_physical_precise_floor(scale), output_size);
        let origin = center - Point::from((half, half));
        let side = half * 2 + 1;

        self.niri.update_render_elements(Some(&output));
        let niri = &self.niri;
        let Some(pixels) = self
            .backend
            .with_primary_renderer(|renderer| {
                niri.capture_pick_color_region(renderer, &output, origin, side)
            })
            .flatten()
        else {
            return;
        };

        let region = PickColorRegion {
            output: output.clone(),
            scale,
            pos,
            output_size,
            origin,
            side,
            pixels,
        };
        let ui = &mut self.niri.pick_color_ui;
        let changed = self
            .backend
            .with_primary_renderer(|renderer| ui.set_region(renderer, region))
            .unwrap_or(false);
        if changed {
            self.niri.queue_redraw(&output);
        }
    }

    pub fn cancel_screenshot(&mut self) {
        if self.niri.screenshot_ui.close() {
            self.niri
                .cursor_manager
                .set_cursor_image(CursorImageStatus::default_named());
            self.niri.queue_redraw_all();
        }

        if self.niri.pick_color.is_some() {
            self.niri.seat.get_pointer().unwrap().unset_grab(
                self,
                SERIAL_COUNTER.next_serial(),
                InputTime::now(),
            );
        }
    }

    pub fn confirm_screenshot(&mut self, write_to_disk: bool) {
        let selection = self.niri.screenshot_ui.selection();
        let (path, ipc_reply, path_reply, selection_reply) = {
            let ScreenshotUi::Open {
                path,
                ipc_reply,
                path_reply,
                selection_reply,
                ..
            } = &mut self.niri.screenshot_ui
            else {
                return;
            };

            (
                path.take(),
                ipc_reply.take(),
                path_reply.take(),
                selection_reply.take(),
            )
        };

        if let Some(selection_reply) = selection_reply {
            let result = selection
                .and_then(|(output, rect, scale)| {
                    let output_geo = self.niri.global_space.output_geometry(&output)?;
                    let rect = rect.to_f64().to_logical(scale);
                    let x1 = rect.loc.x.floor() as i32;
                    let y1 = rect.loc.y.floor() as i32;
                    let x2 = (rect.loc.x + rect.size.w).ceil() as i32;
                    let y2 = (rect.loc.y + rect.size.h).ceil() as i32;

                    Some((
                        output_geo.loc.x + x1,
                        output_geo.loc.y + y1,
                        x2 - x1,
                        y2 - y1,
                    ))
                })
                .ok_or_else(|| {
                    ScreenshotPortalError::Failed(String::from(
                        "cannot resolve screenshot selection geometry",
                    ))
                });
            let _ = selection_reply.try_send(result);
        } else {
            let write_to_disk = write_to_disk || path_reply.is_some();

            self.backend.with_primary_renderer(|renderer| {
                match self.niri.screenshot_ui.capture(renderer) {
                    Ok((size, pixels)) => {
                        let ipc_reply_on_error = ipc_reply.clone();
                        let path_reply_on_error = path_reply.clone();
                        if let Err(err) = self.niri.save_screenshot_with_replies(
                            size,
                            pixels,
                            write_to_disk,
                            path,
                            ipc_reply,
                            path_reply,
                        ) {
                            warn!("error saving screenshot: {err:?}");
                            if let Some(ipc_reply) = ipc_reply_on_error {
                                let _ = ipc_reply
                                    .try_send(Err(format!("error saving screenshot: {err}")));
                            }
                            if let Some(path_reply) = path_reply_on_error {
                                let _ = path_reply.try_send(Err(ScreenshotPortalError::Failed(
                                    format!("error saving screenshot: {err}"),
                                )));
                            }
                        }
                    }
                    Err(err) => {
                        warn!("error capturing screenshot: {err:?}");
                        if let Some(ipc_reply) = ipc_reply {
                            let _ = ipc_reply
                                .try_send(Err(format!("error capturing screenshot: {err}")));
                        }
                        if let Some(path_reply) = path_reply {
                            let _ = path_reply.try_send(Err(ScreenshotPortalError::Failed(
                                format!("error capturing screenshot: {err}"),
                            )));
                        }
                    }
                }
            });
        }

        self.niri.screenshot_ui.close();
        self.niri
            .cursor_manager
            .set_cursor_image(CursorImageStatus::default_named());
        self.niri.queue_redraw_all();
    }

    pub fn screenshot_for_ipc_stdout(
        &mut self,
        action: niri_ipc::Action,
        ipc_reply: ScreenshotReplySender,
    ) {
        let result = match action {
            niri_ipc::Action::Screenshot {
                show_pointer, path, ..
            } => {
                self.open_screenshot_ui_with_reply(show_pointer, path, Some(ipc_reply));
                return;
            }
            niri_ipc::Action::ScreenshotScreen {
                write_to_disk,
                show_pointer,
                path,
                ..
            } => {
                let active = self
                    .niri
                    .layout
                    .active_output()
                    .cloned()
                    .context("no active output to screenshot");
                active.and_then(|active| {
                    let ipc_reply_for_screenshot = ipc_reply.clone();
                    self.backend
                        .with_primary_renderer(|renderer| {
                            self.niri.screenshot_with_reply(
                                renderer,
                                &active,
                                write_to_disk,
                                show_pointer,
                                path,
                                Some(ipc_reply_for_screenshot),
                            )
                        })
                        .context("primary renderer is not available")
                        .and_then(|res| res)
                })
            }
            niri_ipc::Action::ScreenshotWindow {
                id: None,
                write_to_disk,
                show_pointer,
                path,
                ..
            } => {
                let focus = self.niri.layout.focus_with_output();
                let Some((mapped, output)) = focus else {
                    let _ =
                        ipc_reply.try_send(Err(String::from("no focused window to screenshot")));
                    return;
                };

                let ipc_reply_for_screenshot = ipc_reply.clone();
                self.backend
                    .with_primary_renderer(|renderer| {
                        self.niri.screenshot_window_with_reply(
                            renderer,
                            output,
                            mapped,
                            write_to_disk,
                            show_pointer,
                            path,
                            Some(ipc_reply_for_screenshot),
                        )
                    })
                    .context("primary renderer is not available")
                    .and_then(|res| res)
            }
            niri_ipc::Action::ScreenshotWindow {
                id: Some(id),
                write_to_disk,
                show_pointer,
                path,
                ..
            } => {
                let mut windows = self.niri.layout.windows();
                let window = windows.find(|(_, mapped)| mapped.id().get() == id);
                let Some((Some(monitor), mapped)) = window else {
                    let _ = ipc_reply.try_send(Err(format!("window {id} was not found")));
                    return;
                };

                let output = monitor.output();
                let ipc_reply_for_screenshot = ipc_reply.clone();
                self.backend
                    .with_primary_renderer(|renderer| {
                        self.niri.screenshot_window_with_reply(
                            renderer,
                            output,
                            mapped,
                            write_to_disk,
                            show_pointer,
                            path,
                            Some(ipc_reply_for_screenshot),
                        )
                    })
                    .context("primary renderer is not available")
                    .and_then(|res| res)
            }
            _ => {
                let _ = ipc_reply.try_send(Err(String::from(
                    "action does not support screenshot stdout",
                )));
                return;
            }
        };

        if let Err(err) = result {
            let _ = ipc_reply.try_send(Err(err.to_string()));
        }
    }

    pub fn store_unmap_snapshot(&mut self, window: &Window, output: Option<&Output>) {
        // The unmapping tile may have an xray background, in which case we will render xray
        // elements, so they need to be updated.
        self.niri.update_xray_render_elements(output);

        self.backend.with_primary_renderer(|renderer| {
            if let Some(output) = output {
                let mut ctx = RenderCtx {
                    target: RenderTarget::Output,
                    renderer,
                    intent: RenderIntent::Normal,
                    xray: None,
                };

                self.niri.fill_xray_elements(ctx.r(), output);

                // If any background layer has block_out_from, also fill the Screencast xray
                // buffer so the unmap snapshot can render a buffer with blocked-out background.
                //
                // This will be used in Tile::render_snapshot().
                let has_blocked_out = self.niri.has_blocked_out_background_layers(output);
                if has_blocked_out {
                    let screencast_ctx = RenderCtx {
                        target: RenderTarget::Screencast,
                        ..ctx.r()
                    };
                    self.niri.fill_xray_elements(screencast_ctx, output);
                }

                let state = self.niri.output_state.get_mut(output).unwrap();
                self.niri.layout.store_unmap_snapshot(
                    renderer,
                    Some(&mut state.xray),
                    has_blocked_out,
                    window,
                );

                self.niri.clear_xray_elements(output);
            } else {
                self.niri
                    .layout
                    .store_unmap_snapshot(renderer, None, false, window);
            }
        });
    }

    /// Minimizes a window, playing the window-close animation for the disappearing tile.
    pub fn minimize_window(&mut self, window: &Window) {
        if self.niri.layout.is_window_minimized(window) {
            return;
        }

        let surface = window.toplevel().expect("no X11 support").wl_surface();
        let Some((_, output)) = self.niri.layout.find_window_and_output(surface) else {
            return;
        };
        let output = output.cloned();

        // Play the window-close animation for the disappearing window; the layout handles the
        // neighbors sliding in.
        self.store_unmap_snapshot(window, output.as_ref());

        let transaction = crate::utils::transaction::Transaction::new();
        let blocker = transaction.blocker();
        self.backend.with_primary_renderer(|renderer| {
            self.niri
                .layout
                .start_close_animation_for_window(renderer, window, blocker);
        });

        let active_window = self.niri.layout.focus().map(|m| &m.window);
        let was_active = active_window == Some(window);

        self.niri.layout.set_window_minimized(window, true);

        if !transaction.is_last() {
            transaction.register_deadline_timer(&self.niri.event_loop);
        }

        if was_active {
            self.maybe_warp_cursor_to_focus();
        }

        // FIXME: granular.
        self.niri.queue_redraw_all();
    }

    /// Restores a minimized window, optionally focusing it.
    pub fn unminimize_window(&mut self, window: &Window, activate: bool) {
        if !self.niri.layout.is_window_minimized(window) {
            return;
        }

        self.niri.layout.unminimize_window(window, activate);

        if activate {
            self.niri.layer_shell_on_demand_focus = None;
            self.maybe_warp_cursor_to_focus();
        }

        // FIXME: granular.
        self.niri.queue_redraw_all();
    }

    #[cfg(not(feature = "xdp-gnome-screencast"))]
    pub fn set_dynamic_cast_target(&mut self, _target: CastTarget) {}

    #[cfg(feature = "dbus")]
    pub fn on_screen_shot_msg(&mut self, msg: ScreenshotToNiri) {
        match msg {
            ScreenshotToNiri::TakeScreenshot {
                include_cursor,
                reply,
            } => {
                self.handle_take_screenshot(reply, include_cursor);
            }
            ScreenshotToNiri::InteractiveScreenshot(reply) => {
                self.open_screenshot_ui_with_replies(true, None, None, Some(reply), None);
            }
            ScreenshotToNiri::TakeWindow {
                include_cursor,
                reply,
            } => {
                self.handle_take_window(reply, include_cursor);
            }
            ScreenshotToNiri::SelectArea(reply) => {
                self.open_screenshot_ui_with_replies(false, None, None, None, Some(reply));
            }
            ScreenshotToNiri::TakeArea {
                x,
                y,
                width,
                height,
                reply,
            } => {
                self.handle_take_area(reply, x, y, width, height);
            }
            ScreenshotToNiri::CancelScreenshot => {
                self.cancel_screenshot();
            }
            ScreenshotToNiri::PickColor(tx) => {
                self.handle_pick_color(tx, false);
            }
        }
    }

    #[cfg(feature = "dbus")]
    fn handle_take_screenshot(&mut self, reply: ScreenshotPathReplySender, include_cursor: bool) {
        let _span = tracy_client::span!("TakeScreenshot");

        let rv = self.backend.with_primary_renderer(|renderer| {
            self.niri
                .screenshot_all_outputs(renderer, include_cursor, reply.clone())
        });

        match rv {
            None => {
                let _ = reply.try_send(Err(ScreenshotPortalError::Failed(String::from(
                    "primary renderer is not available",
                ))));
            }
            Some(Err(err)) => {
                warn!("error taking a screenshot: {err:?}");
                let _ = reply.try_send(Err(ScreenshotPortalError::Failed(err.to_string())));
            }
            Some(Ok(())) => (),
        }
    }

    #[cfg(feature = "dbus")]
    fn handle_take_window(&mut self, reply: ScreenshotPathReplySender, include_cursor: bool) {
        let Some((mapped, output)) = self.niri.layout.focus_with_output() else {
            let _ = reply.try_send(Err(ScreenshotPortalError::Failed(String::from(
                "no focused window to screenshot",
            ))));
            return;
        };

        let reply_on_error = reply.clone();
        let result = self.backend.with_primary_renderer(|renderer| {
            self.niri.screenshot_window_with_replies(
                renderer,
                output,
                mapped,
                true,
                include_cursor,
                None,
                None,
                Some(reply),
            )
        });

        match result {
            None => {
                let _ = reply_on_error.try_send(Err(ScreenshotPortalError::Failed(String::from(
                    "primary renderer is not available",
                ))));
            }
            Some(Err(err)) => {
                warn!("error taking a window screenshot: {err:?}");
                let _ =
                    reply_on_error.try_send(Err(ScreenshotPortalError::Failed(err.to_string())));
            }
            Some(Ok(())) => (),
        }
    }

    #[cfg(feature = "dbus")]
    fn handle_take_area(
        &mut self,
        reply: ScreenshotPathReplySender,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
    ) {
        if width <= 0 || height <= 0 {
            let _ = reply.try_send(Err(ScreenshotPortalError::Failed(String::from(
                "screenshot area is empty",
            ))));
            return;
        }

        let area = Rectangle::new(Point::from((x, y)), Size::from((width, height)));
        let Some((output, output_geo)) = self.niri.global_space.outputs().find_map(|output| {
            let geo = self.niri.global_space.output_geometry(output)?;
            let right = area.loc.x.checked_add(area.size.w)?;
            let bottom = area.loc.y.checked_add(area.size.h)?;
            (area.loc.x >= geo.loc.x
                && area.loc.y >= geo.loc.y
                && right <= geo.loc.x + geo.size.w
                && bottom <= geo.loc.y + geo.size.h)
                .then(|| (output.clone(), geo))
        }) else {
            let _ = reply.try_send(Err(ScreenshotPortalError::Failed(String::from(
                "screenshot area must be contained by one output",
            ))));
            return;
        };

        let local_area = Rectangle::new(area.loc - output_geo.loc, area.size);
        let reply_on_error = reply.clone();
        let result = self.backend.with_primary_renderer(|renderer| {
            self.niri
                .screenshot_area_with_reply(renderer, &output, local_area, reply)
        });

        match result {
            None => {
                let _ = reply_on_error.try_send(Err(ScreenshotPortalError::Failed(String::from(
                    "primary renderer is not available",
                ))));
            }
            Some(Err(err)) => {
                warn!("error taking an area screenshot: {err:?}");
                let _ =
                    reply_on_error.try_send(Err(ScreenshotPortalError::Failed(err.to_string())));
            }
            Some(Ok(())) => (),
        }
    }

    #[cfg(feature = "dbus")]
    pub fn on_gnome_shell_msg(&mut self, msg: ShellToNiri) {
        match msg {
            ShellToNiri::GrabAccelerators {
                accelerators,
                results: tx,
            } => {
                trace!("GrabAccelerators: requesting grab accelerators: {accelerators:?}");
                let results = self
                    .niri
                    .global_shortcuts_portal_binds
                    .grab_accelerators(&accelerators);

                trace!("GrabAccelerators: returning actions: {results:?}");
                if let Err(err) = tx.send_blocking(results) {
                    warn!("error sending grab accelerators result to gnome shell: {err:?}");
                }
            }
            ShellToNiri::UngrabAccelerators {
                actions,
                result: tx,
            } => {
                trace!("UngrabAccelerators: requesting ungrab accelerators: {actions:?}",);
                let result = self
                    .niri
                    .global_shortcuts_portal_binds
                    .ungrab_accelerators(&actions);

                trace!("UngrabAccelerators: returning result: {result:?}");
                if let Err(err) = tx.send_blocking(result) {
                    warn!("error sending ungrab accelerators result to gnome shell: {err:?}");
                }
            }
        }
    }

    #[cfg(feature = "dbus")]
    pub fn on_introspect_msg(
        &mut self,
        to_introspect: &async_channel::Sender<NiriToIntrospect>,
        msg: IntrospectToNiri,
    ) {
        use crate::utils::with_toplevel_role;

        let IntrospectToNiri::GetWindows = msg;
        let _span = tracy_client::span!("GetWindows");

        let mut windows = HashMap::new();

        #[cfg(feature = "xdp-gnome-screencast")]
        windows.insert(
            self.niri.casting.dynamic_cast_id_for_portal.get(),
            gnome_shell_introspect::WindowProperties {
                title: String::from("niri Dynamic Cast Target"),
                app_id: String::from("rs.bxt.niri.desktop"),
            },
        );

        self.niri.layout.with_windows(|mapped, _, _, _| {
            let id = mapped.id().get();
            let props = with_toplevel_role(mapped.toplevel(), |role| {
                gnome_shell_introspect::WindowProperties {
                    title: role.title.clone().unwrap_or_default(),
                    app_id: role
                        .app_id
                        .as_ref()
                        // We don't do proper .desktop file tracking (it's quite involved), and
                        // Wayland windows can set any app id they want. However, this seems to
                        // work well enough in practice.
                        .map(|app_id| format!("{app_id}.desktop"))
                        .unwrap_or_default(),
                }
            });

            windows.insert(id, props);
        });

        let msg = NiriToIntrospect::Windows(windows);
        if let Err(err) = to_introspect.send_blocking(msg) {
            warn!("error sending windows to introspect: {err:?}");
        }
    }

    #[cfg(feature = "dbus")]
    pub fn on_login1_msg(&mut self, msg: Login1ToNiri) {
        match msg {
            Login1ToNiri::LidClosedChanged(is_closed) => {
                trace!("login1 lid {}", if is_closed { "closed" } else { "opened" });
                self.set_lid_closed(is_closed);
            }
            Login1ToNiri::PrepareForSleep(start) => {
                trace!(
                    "login1 {}",
                    if start { "going to sleep" } else { "woke up" }
                );
                let until = if start {
                    Duration::MAX
                } else {
                    get_monotonic_time() + POWER_KEY_IGNORE_AFTER_WAKE
                };
                self.niri.ignore_power_key_until = Some(until);
            }
        }
    }

    #[cfg(feature = "dbus")]
    pub fn on_locale1_msg(&mut self, msg: Locale1ToNiri) {
        let Locale1ToNiri::XkbChanged(xkb) = msg;

        trace!("locale1 xkb settings changed: {xkb:?}");
        let xkb = self.niri.xkb_from_locale1.insert(xkb);

        {
            let config = self.niri.config.borrow();
            if config.input.keyboard.xkb != Xkb::default() {
                trace!("ignoring locale1 xkb change because niri config has xkb settings");
                return;
            }
        }

        let xkb = xkb.clone();
        self.set_xkb_config(xkb.to_xkb_config());
        self.ipc_keyboard_layouts_changed();
    }
}

fn reset_damage_tracker_if_changed(
    tracker: &mut OutputDamageTracker,
    size: Size<i32, Physical>,
    scale: Scale<f64>,
    transform: Transform,
) {
    let OutputModeSource::Static {
        size: last_size,
        scale: last_scale,
        transform: last_transform,
    } = tracker.mode().clone()
    else {
        unreachable!("damage tracker must have static mode");
    };

    if size != last_size || scale != last_scale || transform != last_transform {
        *tracker = OutputDamageTracker::new(size, scale, transform);
    }
}

impl Niri {
    fn screen_cast_picker_is_open(&self) -> bool {
        #[cfg(feature = "xdp-gnome-screencast")]
        {
            self.screen_cast_picker.is_open()
        }
        #[cfg(not(feature = "xdp-gnome-screencast"))]
        {
            false
        }
    }

    pub(crate) fn screen_cast_picker_is_visible(&self) -> bool {
        #[cfg(feature = "xdp-gnome-screencast")]
        {
            self.screen_cast_picker.is_visible()
        }
        #[cfg(not(feature = "xdp-gnome-screencast"))]
        {
            false
        }
    }

    /// For fullscreen HDR passthrough: if `output` is showing a fullscreen window whose surface
    /// carries an HDR (PQ / BT.2020) image description, returns that description. The TTY backend
    /// uses this to decide whether to signal HDR on the connector in auto mode, and which metadata
    /// to attach.
    ///
    /// The whole surface tree is searched, not just the toplevel surface: winewayland (Proton)
    /// presents Vulkan content on a subsurface of the toplevel and attaches the HDR image
    /// description there.
    pub fn output_hdr_image_description(&self, output: &Output) -> Option<ImageDescription> {
        let window = self.layout.monitor_for_output(output)?.active_window()?;
        if !window.sizing_mode().is_fullscreen() {
            return None;
        }
        surface_tree_hdr_description(window.toplevel().wl_surface())
    }

    /// Returns the HDR config of an output, but only if the output can actually do HDR
    /// (driver + sink capabilities probed by the backend), together with those capabilities.
    fn output_hdr_config(
        &self,
        output: &Output,
    ) -> Option<(niri_config::output::Hdr, OutputHdrCaps)> {
        let caps = *output.user_data().get::<OutputHdrCaps>()?;
        if !caps.supported {
            return None;
        }
        let name = output.user_data().get::<OutputName>()?;
        let hdr = self.config.borrow().outputs.find(name)?.hdr.clone()?;
        Some((hdr, caps))
    }

    /// The PQ/BT.2020 image description describing an HDR output, with luminances from the
    /// sink's EDID and the configured SDR reference white.
    fn hdr_blend_description(
        hdr: &niri_config::output::Hdr,
        caps: OutputHdrCaps,
    ) -> ImageDescription {
        // Same placeholder as build_hdr_metadata() in the TTY backend uses for sinks whose
        // EDID doesn't provide luminance data.
        let max_luminance = if caps.max_luminance > 0 {
            u32::from(caps.max_luminance)
        } else {
            500
        };
        let reference_luminance = hdr.reference_luminance.map(|v| v.0).unwrap_or(203.) as u32;
        ImageDescription {
            transfer: CmTransferFunction::St2084Pq,
            primaries: CmPrimariesOption {
                named: Some(CmPrimaries::Bt2020),
                values: None,
            },
            max_cll: (caps.max_luminance > 0).then(|| u32::from(caps.max_luminance)),
            max_fall: (caps.max_frame_avg_luminance > 0)
                .then(|| u32::from(caps.max_frame_avg_luminance)),
            mastering_luminance: None,
            mastering_primaries: None,
            luminances: Some((
                u32::from(caps.min_luminance),
                max_luminance,
                reference_luminance,
            )),
            windows_scrgb: false,
            windows_bt2100: false,
        }
    }

    /// The image description describing how this output is presented (its blend space).
    ///
    /// With `hdr mode="on"`, an HDR-capable output always reports its PQ/BT.2020 description.
    /// In auto mode it reports PQ only while HDR is actually engaged (fullscreen HDR content),
    /// so clients are never told the output is in HDR before the connector is.
    pub fn output_blend_description(&self, output: &Output) -> ImageDescription {
        let Some((hdr, caps)) = self.output_hdr_config(output) else {
            return ImageDescription::SRGB;
        };
        match hdr.mode {
            HdrMode::On => Self::hdr_blend_description(&hdr, caps),
            HdrMode::Auto => {
                if self.output_hdr_image_description(output).is_some() {
                    Self::hdr_blend_description(&hdr, caps)
                } else {
                    ImageDescription::SRGB
                }
            }
        }
    }

    pub(crate) fn output_capture_reference_luminance(&self, output: &Output) -> f64 {
        let desc = self.output_blend_description(output);
        desc.luminances
            .map(|(_, _, reference)| reference as f64)
            .unwrap_or(DEFAULT_REFERENCE_LUMINANCE)
    }

    /// The image description we'd prefer a window to use, given the output it is on.
    ///
    /// With `hdr mode="on"`, every window on the output is told to prefer PQ upfront — this is
    /// what lets applications that only probe HDR support once at startup (e.g. many SDL
    /// games) detect it. In auto mode, only the active fullscreen window is told to prefer PQ
    /// (even while its content is still SDR): clients that listen for `preferred_changed`
    /// then switch to HDR output, which in turn engages HDR on the connector.
    fn preferred_description_for_window(
        &self,
        window: &Mapped,
        output: &Output,
    ) -> ImageDescription {
        let Some((hdr, caps)) = self.output_hdr_config(output) else {
            return ImageDescription::SRGB;
        };
        match hdr.mode {
            HdrMode::On => Self::hdr_blend_description(&hdr, caps),
            HdrMode::Auto => {
                let is_active_fullscreen = window.sizing_mode().is_fullscreen()
                    && self
                        .layout
                        .monitor_for_output(output)
                        .and_then(|mon| mon.active_window())
                        .is_some_and(|active| active.id() == window.id());
                if is_active_fullscreen {
                    Self::hdr_blend_description(&hdr, caps)
                } else {
                    ImageDescription::SRGB
                }
            }
        }
    }

    /// The image description we'd prefer the given surface to use.
    pub fn preferred_surface_description(&self, surface: &WlSurface) -> ImageDescription {
        // Resolve subsurfaces to their root: winewayland presents Vulkan content on a
        // subsurface of the toplevel and may query color feedback there.
        let mut root = surface.clone();
        while let Some(parent) = get_parent(&root) {
            root = parent;
        }

        if let Some((window, Some(output))) = self.layout.find_window_and_output(&root) {
            return self.preferred_description_for_window(window, output);
        }
        // Non-toplevel surfaces (e.g. layer shell): prefer the output's blend space.
        if let Some(output) = self.output_for_root(&root) {
            let output = output.clone();
            return self.output_blend_description(&output);
        }
        ImageDescription::SRGB
    }

    /// Sends color-management change notifications for outputs and surfaces whose
    /// blend/preferred image descriptions changed.
    ///
    /// Called from the refresh loop; the smithay-side notifications are deduplicated, and the
    /// per-output cache below avoids spurious `image_description_changed` events.
    pub fn refresh_color_management(&mut self) {
        let _span = tracy_client::span!("Niri::refresh_color_management");

        let outputs: Vec<Output> = self.global_space.outputs().cloned().collect();
        for output in &outputs {
            let desc = self.output_blend_description(output);
            let Some(state) = self.output_state.get_mut(output) else {
                continue;
            };
            if state.blend_description != Some(desc) {
                state.blend_description = Some(desc);
                self.color_management_state
                    .output_description_changed(output);
            }
        }

        let mut updates: Vec<(WlSurface, ImageDescription)> = Vec::new();
        for (monitor, window) in self.layout.windows() {
            let Some(output) = monitor.map(|mon| mon.output()) else {
                continue;
            };
            let desc = self.preferred_description_for_window(window, output);
            updates.push((window.toplevel().wl_surface().clone(), desc));
        }
        for output in &outputs {
            let blend = self.output_blend_description(output);
            for layer in layer_map_for_output(output).layers() {
                updates.push((layer.wl_surface().clone(), blend));
            }
        }
        for (surface, desc) in updates {
            self.color_management_state
                .preferred_changed(&surface, desc);
        }
    }

    pub fn new(
        config: Rc<RefCell<Config>>,
        event_loop: LoopHandle<'static, State>,
        stop_signal: LoopSignal,
        display: Display<State>,
        backend: &Backend,
        create_wayland_socket: bool,
        is_session_instance: bool,
    ) -> Self {
        let _span = tracy_client::span!("Niri::new");

        let (executor, scheduler) = calloop::futures::executor().unwrap();
        event_loop.insert_source(executor, |_, _, _| ()).unwrap();

        let display_handle = display.handle();
        let config_ = config.borrow();
        let config_file_output_config = config_.outputs.clone();

        let mut animation_clock = Clock::default();

        let rate = 1.0 / config_.animations.slowdown.max(0.001);
        animation_clock.set_rate(rate);
        animation_clock.set_complete_instantly(config_.animations.off);

        let layout = Layout::new(animation_clock.clone(), &config_);

        let (blocker_cleared_tx, blocker_cleared_rx) = mpsc::channel();

        fn client_is_unrestricted(client: &Client) -> bool {
            !client.get_data::<ClientState>().unwrap().restricted
        }

        let compositor_state = CompositorState::new_v6::<State>(&display_handle);
        let xdg_shell_state = XdgShellState::new_with_capabilities::<State>(
            &display_handle,
            [
                WmCapabilities::Fullscreen,
                WmCapabilities::Maximize,
                WmCapabilities::Minimize,
            ],
        );
        let xdg_decoration_state =
            XdgDecorationState::new_with_filter::<State, _>(&display_handle, |client| {
                client
                    .get_data::<ClientState>()
                    .unwrap()
                    .can_view_decoration_globals
            });
        let kde_decoration_state = KdeDecorationState::new_with_filter::<State, _>(
            &display_handle,
            // If we want CSD we will hide the global.
            KdeDecorationsMode::Server,
            |client| {
                client
                    .get_data::<ClientState>()
                    .unwrap()
                    .can_view_decoration_globals
            },
        );
        let layer_shell_state = WlrLayerShellState::new_with_filter::<State, _>(
            &display_handle,
            client_is_unrestricted,
        );
        let session_lock_state =
            SessionLockManagerState::new::<State, _>(&display_handle, client_is_unrestricted);
        let shm_state = ShmState::new::<State>(
            &display_handle,
            vec![wl_shm::Format::Xbgr8888, wl_shm::Format::Abgr8888],
        );
        let output_manager_state =
            OutputManagerState::new_with_xdg_output::<State>(&display_handle);
        let dmabuf_state = DmabufState::new();
        let fractional_scale_manager_state =
            FractionalScaleManagerState::new::<State>(&display_handle);
        let mut seat_state = SeatState::new();
        let tablet_state = TabletManagerState::new::<State>(&display_handle);
        let pointer_gestures_state = PointerGesturesState::new::<State>(&display_handle);
        let relative_pointer_state = RelativePointerManagerState::new::<State>(&display_handle);
        let pointer_constraints_state = PointerConstraintsState::new::<State>(&display_handle);
        let pointer_warp_manager = PointerWarpManager::new::<State>(&display_handle);
        let idle_notifier_state = IdleNotifierState::new(&display_handle, event_loop.clone());
        let idle_inhibit_manager_state = IdleInhibitManagerState::new::<State>(&display_handle);
        let data_device_state = DataDeviceState::new::<State>(&display_handle);
        let primary_selection_state =
            PrimarySelectionState::new_with_filter::<State, _>(&display_handle, |client| {
                !client
                    .get_data::<ClientState>()
                    .unwrap()
                    .primary_selection_disabled
            });
        let wlr_data_control_state = WlrDataControlState::new::<State, _>(
            &display_handle,
            Some(&primary_selection_state),
            client_is_unrestricted,
        );
        let ext_data_control_state = ExtDataControlState::new::<State, _>(
            &display_handle,
            Some(&primary_selection_state),
            client_is_unrestricted,
        );
        let presentation_state =
            PresentationState::new::<State>(&display_handle, Monotonic::ID as u32);
        let tearing_control_state = TearingControlState::new::<State>(&display_handle);
        let content_type_state = ContentTypeState::new::<State>(&display_handle);
        let security_context_state =
            SecurityContextState::new::<State, _>(&display_handle, client_is_unrestricted);

        let text_input_state = TextInputManagerState::new::<State>(&display_handle);
        let input_method_state =
            InputMethodManagerState::new::<State, _>(&display_handle, client_is_unrestricted);
        let keyboard_shortcuts_inhibit_state =
            KeyboardShortcutsInhibitState::new::<State>(&display_handle);
        let virtual_keyboard_state =
            VirtualKeyboardManagerState::new::<State, _>(&display_handle, client_is_unrestricted);
        let virtual_pointer_state =
            VirtualPointerManagerState::new::<State, _>(&display_handle, client_is_unrestricted);
        let foreign_toplevel_state =
            ForeignToplevelManagerState::new::<State, _>(&display_handle, client_is_unrestricted);
        let ext_workspace_state =
            ExtWorkspaceManagerState::new::<State, _>(&display_handle, client_is_unrestricted);
        let mut output_management_state =
            OutputManagementManagerState::new::<State, _>(&display_handle, client_is_unrestricted);
        output_management_state.on_config_changed(config_.outputs.clone());
        let screencopy_state =
            ScreencopyManagerState::new::<State, _>(&display_handle, client_is_unrestricted);
        let image_capture_source_state = ImageCaptureSourceState::new();
        let output_capture_source_state = OutputCaptureSourceState::new_with_filter::<State, _>(
            &display_handle,
            client_is_unrestricted,
        );
        let image_copy_capture_state = ImageCopyCaptureState::new_with_filter::<State, _>(
            &display_handle,
            client_is_unrestricted,
        );
        let viewporter_state = ViewporterState::new::<State>(&display_handle);
        let background_effect_state = BackgroundEffectState::new::<State>(&display_handle);
        let kde_blur_state = KdeBlurState::new::<State>(&display_handle);
        let xdg_foreign_state = XdgForeignState::new::<State>(&display_handle);

        let is_tty = matches!(backend, Backend::Tty(_));
        let gamma_control_manager_state =
            GammaControlManagerState::new::<State, _>(&display_handle, move |client| {
                is_tty && !client.get_data::<ClientState>().unwrap().restricted
            });
        // Advertise color management only when at least one output opts into HDR in the config. This
        // keeps HDR fully opt-in and off by default — with no `hdr` config, niri behaves exactly as
        // before. Actual HDR signalling is additionally restricted to the TTY backend (it lives in
        // `Tty::render`), so advertising on winit/headless is harmless. (Snapshot taken at startup;
        // toggling `hdr` in the config needs a restart to (un)advertise the global.)
        let advertise_color_management = config.borrow().outputs.0.iter().any(|o| o.hdr.is_some());
        let color_management_state = ColorManagementState::new::<State, _>(
            &display_handle,
            // ext_linear is what Mesa's Vulkan WSI needs (in combination with sRGB primaries
            // and extended_target_volume) to advertise scRGB
            // (VK_COLOR_SPACE_EXTENDED_SRGB_LINEAR_EXT) swapchains, which in turn is what
            // Windows games running under Proton probe for scRGB HDR support; see
            // `render_helpers::blend` for how the linear content is composited.
            [
                CmTransferFunction::Srgb,
                CmTransferFunction::Gamma22,
                CmTransferFunction::ExtLinear,
                CmTransferFunction::St2084Pq,
            ],
            [CmPrimaries::Srgb, CmPrimaries::Bt2020],
            // Mastering-metadata features so HDR clients can convey it without erroring.
            // Extended target volume: the mastering metadata is forwarded to the sink (HDR
            // infoframe) rather than used for gamut mapping, so target volumes exceeding the
            // primary volume are fine. Windows scRGB: rendered with a dedicated blend-space
            // encode (see `render_helpers::blend`).
            [
                Feature::Parametric,
                Feature::SetMasteringDisplayPrimaries,
                Feature::SetPrimaries,
                Feature::ExtendedTargetVolume,
                Feature::SetLuminances,
                Feature::WindowsScrgb,
                Feature::WindowsBt2100,
            ],
            [CmRenderIntent::Perceptual],
            move |_client| advertise_color_management,
        );
        let activation_state = XdgActivationState::new::<State>(&display_handle);
        event_loop
            .insert_source(
                Timer::from_duration(XDG_ACTIVATION_TOKEN_TIMEOUT),
                |_, _, state| {
                    state.niri.activation_state.retain_tokens(|_, token_data| {
                        token_data.timestamp.elapsed() < XDG_ACTIVATION_TOKEN_TIMEOUT
                    });
                    TimeoutAction::ToDuration(XDG_ACTIVATION_TOKEN_TIMEOUT)
                },
            )
            .unwrap();

        let mutter_x11_interop_state =
            MutterX11InteropManagerState::new::<State, _>(&display_handle, move |_| true);
        let fifo_manager_state = FifoManagerState::new::<State>(&display_handle);

        #[cfg(test)]
        let single_pixel_buffer_state = SinglePixelBufferState::new::<State>(&display_handle);

        // Apps launched for the agent see only the agent seat.
        #[cfg(feature = "agent")]
        let mut seat: Seat<State> = seat_state.new_wl_seat_with_filter(
            &display_handle,
            backend.seat_name(),
            crate::agent::sees_user_seat,
        );
        #[cfg(not(feature = "agent"))]
        let mut seat: Seat<State> = seat_state.new_wl_seat(&display_handle, backend.seat_name());
        let keyboard = match seat.add_keyboard(
            config_.input.keyboard.xkb.to_xkb_config(),
            config_.input.keyboard.repeat_delay.into(),
            config_.input.keyboard.repeat_rate.into(),
        ) {
            Err(err) => {
                if let smithay::input::keyboard::Error::BadKeymap = err {
                    warn!("error loading the configured xkb keymap, trying default");
                } else {
                    warn!("error adding keyboard: {err:?}");
                }
                seat.add_keyboard(
                    Default::default(),
                    config_.input.keyboard.repeat_delay.into(),
                    config_.input.keyboard.repeat_rate.into(),
                )
                .unwrap()
            }
            Ok(keyboard) => keyboard,
        };
        if config_.input.keyboard.numlock {
            let mut modifier_state = keyboard.modifier_state();
            modifier_state.num_lock = true;
            keyboard.set_modifier_state(modifier_state);
        }
        seat.add_pointer();

        #[cfg(feature = "agent")]
        let mut agent = (!config_.agent.off).then(|| {
            crate::agent::AgentState::new(&mut seat_state, &display_handle, &config_, &seat)
        });

        let cursor_shape_manager_state = CursorShapeManagerState::new::<State>(&display_handle);
        let cursor_manager =
            CursorManager::new(&config_.cursor.xcursor_theme, config_.cursor.xcursor_size);

        let mod_key = backend.mod_key(&config.borrow());
        let mods_with_mouse_binds = mods_with_mouse_binds(mod_key, &config_.binds);
        let mods_with_horizontal_wheel_binds =
            mods_with_horizontal_wheel_binds(mod_key, &config_.binds);
        let mods_with_vertical_wheel_binds =
            mods_with_vertical_wheel_binds(mod_key, &config_.binds);
        let mods_with_finger_scroll_binds = mods_with_finger_scroll_binds(mod_key, &config_.binds);
        let mods_with_tablet_stylus_binds = mods_with_tablet_stylus_binds(mod_key, &config_.binds);

        let screenshot_ui = ScreenshotUi::new(animation_clock.clone(), config.clone());
        let window_mru_ui = WindowMruUi::new(config.clone());
        #[cfg(feature = "xdp-gnome-screencast")]
        let screen_cast_picker = ScreenCastPickerUi::new(animation_clock.clone(), config.clone());
        let config_error_notification =
            ConfigErrorNotification::new(animation_clock.clone(), config.clone());

        let mut hotkey_overlay = HotkeyOverlay::new(config.clone(), mod_key);
        if !config_.hotkey_overlay.skip_at_startup {
            hotkey_overlay.show();
        }

        let exit_confirm_dialog = ExitConfirmDialog::new(animation_clock.clone(), config.clone());

        #[cfg(feature = "dbus")]
        let global_shortcuts = GlobalShortcutsPortalBinds::new();

        #[cfg(feature = "dbus")]
        let a11y = A11y::new(event_loop.clone());

        // This timer's purpose is not only to send frame callbacks to invisible surfaces,
        // but also to generally wake up the event loop periodically. Which is a bit unfortunate
        // from the power usage standpoint. Currently, at least these things rely on it:
        //
        // - Clear expired wlr-screencopy casts (they have a deadline but don't set their own
        //   timer).
        // - Refresh the FDO ScreenSaver inhibit value (it doesn't wake up the event loop when
        //   changing it).
        // - Advance layout animations and clean up workspaces even when outputs are not redrawing
        //   (e.g. during power-off-monitors).
        //
        // Some of these would be fairly easy to fix, but the advance animations one sounds harder.
        // And there isn't really a benefit to fixing these one by one instead of all at once (and
        // completely stopping this timer).
        //
        // FIXME: fix all of these and keep this timer stopped in most cases.
        event_loop
            .insert_source(
                Timer::from_duration(Duration::from_secs(1)),
                |_, _, state| {
                    let throttle_fps = state.niri.send_throttle_frame_callbacks();
                    // Keep this timer running at least once a second.
                    let secs = 1. / f64::max(throttle_fps, 1.);
                    TimeoutAction::ToDuration(Duration::from_secs_f64(secs))
                },
            )
            .unwrap();

        let socket_name = create_wayland_socket.then(|| {
            let socket_source = ListeningSocketSource::new_auto().unwrap();
            let socket_name = socket_source.socket_name().to_os_string();
            event_loop
                .insert_source(socket_source, move |client, _, state| {
                    state.niri.insert_client(NewClient {
                        client,
                        restricted: false,
                        credentials_unknown: false,
                    });
                })
                .unwrap();
            socket_name
        });

        #[cfg(feature = "agent")]
        if let (Some(agent), Some(socket_name)) = (&mut agent, &socket_name) {
            agent.create_socket(&event_loop, socket_name);
        }

        let ipc_server = match IpcServer::start(&event_loop, socket_name.as_deref()) {
            Ok(server) => Some(server),
            Err(err) => {
                warn!("error starting IPC server: {err:?}");
                None
            }
        };

        #[cfg(feature = "xdp-gnome-screencast")]
        let screencasting = Screencasting::new(&event_loop);

        let display_source = Generic::new(display, Interest::READ, Mode::Level);
        event_loop
            .insert_source(display_source, |_, display, state| {
                // SAFETY: we don't drop the display.
                unsafe {
                    display.get_mut().dispatch_clients(state).unwrap();
                }
                Ok(PostAction::Continue)
            })
            .unwrap();

        event_loop
            .insert_source(
                Timer::from_duration(Duration::from_secs(60)),
                |_, _, state| {
                    let _span = tracy_client::span!("startup timeout");
                    state.niri.is_at_startup = false;
                    state.niri.recompute_window_rules();
                    state.niri.recompute_layer_rules();
                    TimeoutAction::Drop
                },
            )
            .unwrap();

        let magnifier_zoom_factor = config_.magnifier.zoom_factor;
        drop(config_);
        let mut niri = Self {
            config,
            config_file_output_config,
            config_file_watcher: None,

            event_loop,
            scheduler,
            stop_signal,
            socket_name,
            display_handle,
            is_session_instance,
            start_time: Instant::now(),
            is_at_startup: true,
            clock: animation_clock,

            layout,
            global_space: Space::default(),
            sorted_outputs: Vec::default(),
            output_state: HashMap::new(),
            unmapped_windows: HashMap::new(),
            unmapped_layer_surfaces: HashSet::new(),
            mapped_layer_surfaces: HashMap::new(),
            root_surface: HashMap::new(),
            dmabuf_pre_commit_hook: HashMap::new(),
            blocker_cleared_tx,
            blocker_cleared_rx,
            monitors_active: true,
            is_lid_closed: false,
            ignore_power_key_until: None,
            touchpad_disabled_by_toggle: false,

            devices: HashSet::new(),
            tablets: HashMap::new(),
            touch: HashSet::new(),

            pointer_shake_energy: 0.0,
            pointer_last_position: None,
            pointer_last_time: None,
            pointer_enlarged_until: None,
            pointer_scale_animation: None,
            pointer_grow_zoom: 1.0,

            magnifier_active: false,
            magnifier_zoom: magnifier_zoom_factor,
            magnifier_animation: None,
            magnifier_capture: Cell::new(false),
            pick_color_capture: Cell::new(false),
            magnifier_center: RefCell::new(None),
            magnifier_center_anim: None,

            compositor_state,
            xdg_shell_state,
            xdg_decoration_state,
            kde_decoration_state,
            layer_shell_state,
            session_lock_state,
            foreign_toplevel_state,
            ext_workspace_state,
            output_management_state,
            screencopy_state,
            image_capture_source_state,
            output_capture_source_state,
            image_copy_capture_state,
            image_copy_sessions: Vec::new(),
            image_copy_cursor_sessions: Vec::new(),
            viewporter_state,
            background_effect_state,
            kde_blur_state,
            xdg_foreign_state,
            text_input_state,
            input_method_state,
            keyboard_shortcuts_inhibit_state,
            virtual_keyboard_state,
            virtual_pointer_state,
            shm_state,
            output_manager_state,
            dmabuf_state,
            syncobj_state: None,
            fractional_scale_manager_state,
            seat_state,
            tablet_state,
            pointer_gestures_state,
            relative_pointer_state,
            pointer_constraints_state,
            pointer_warp_manager,
            idle_notifier_state,
            idle_inhibit_manager_state,
            data_device_state,
            primary_selection_state,
            wlr_data_control_state,
            ext_data_control_state,
            popups: PopupManager::default(),
            popup_grab: None,
            #[cfg(feature = "agent")]
            agent,
            suppressed_keys: HashSet::new(),
            suppressed_buttons: HashSet::new(),
            pending_release_binds: HashMap::new(),
            pending_mouse_release_binds: HashMap::new(),
            pending_tablet_release_binds: HashMap::new(),
            bind_cooldown_timers: HashMap::new(),
            bind_repeat_timer: Option::default(),
            presentation_state,
            tearing_control_state,
            content_type_state,
            security_context_state,
            gamma_control_manager_state,
            color_management_state,
            activation_state,
            mutter_x11_interop_state,
            fifo_manager_state,
            #[cfg(test)]
            single_pixel_buffer_state,

            seat,
            keyboard_focus: KeyboardFocus::Layout { surface: None },
            layer_shell_on_demand_focus: None,
            grid_mouse_focus: GridMouseFocus::default(),
            idle_inhibiting_surfaces: HashSet::new(),
            is_fdo_idle_inhibited: Arc::new(AtomicBool::new(false)),
            keyboard_shortcuts_inhibiting_surfaces: HashMap::new(),
            xkb_from_locale1: None,
            virtual_keyboard_keymap: None,
            configured_keymap: None,
            cursor_manager,
            cursor_texture_cache: Default::default(),
            cursor_shape_manager_state,
            dnd_icon: None,
            outputs_overlapping_pointer: Vec::new(),
            pointer_contents: PointContents::default(),
            pointer_visibility: PointerVisibility::Visible,
            pointer_inactivity_timer: None,
            pointer_inactivity_timer_got_reset: false,
            notified_activity_this_iteration: false,
            pointer_inside_hot_corner: false,
            pointer_constraint_position_hint: None,
            tablet_cursor_location: None,
            gesture_swipe_3f_cumulative: None,
            overview_scroll_swipe_gesture: ScrollSwipeGesture::new(),
            vertical_wheel_tracker: ScrollTracker::new(120),
            horizontal_wheel_tracker: ScrollTracker::new(120),
            mods_with_mouse_binds,
            mods_with_horizontal_wheel_binds,
            mods_with_vertical_wheel_binds,
            mods_with_tablet_stylus_binds,

            // 10 is copied from Clutter: DISCRETE_SCROLL_STEP.
            vertical_finger_scroll_tracker: ScrollTracker::new(10),
            horizontal_finger_scroll_tracker: ScrollTracker::new(10),
            mods_with_finger_scroll_binds,

            lock_state: LockState::Unlocked,
            locked_hint: None,

            screenshot_ui,
            pick_color_ui: PickColorUi::new(),
            config_error_notification,
            hotkey_overlay,
            exit_confirm_dialog,
            #[cfg(feature = "dbus")]
            global_shortcuts_portal_binds: global_shortcuts,

            window_mru_ui,
            pending_mru_commit: None,

            #[cfg(feature = "xdp-gnome-screencast")]
            screen_cast_picker,

            pick_window: None,
            pick_color: None,

            debug_draw_opaque_regions: false,
            debug_draw_damage: false,

            #[cfg(feature = "dbus")]
            dbus: None,
            #[cfg(feature = "dbus")]
            a11y_manager: None,
            #[cfg(feature = "dbus")]
            a11y,
            #[cfg(feature = "dbus")]
            inhibit_power_key_fd: None,
            #[cfg(feature = "dbus")]
            gnome_shell: None,

            ipc_server,
            ipc_outputs_changed: false,

            satellite: None,

            #[cfg(feature = "xdp-gnome-screencast")]
            casting: screencasting,

            #[cfg(test)]
            test_action_count: 0,
        };

        niri.reset_pointer_inactivity_timer();

        niri
    }

    pub fn insert_client(&mut self, client: NewClient) {
        self.insert_client_inner(client, false);
    }

    /// Inserts a client that connected through the agent socket.
    #[cfg(feature = "agent")]
    pub fn insert_agent_client(&mut self, client: NewClient) {
        self.insert_client_inner(client, true);
    }

    fn insert_client_inner(&mut self, client: NewClient, agent: bool) {
        #[cfg(not(feature = "agent"))]
        let _ = agent;

        let NewClient {
            client,
            restricted,
            credentials_unknown,
        } = client;

        let config = self.config.borrow();
        let data = Arc::new(ClientState {
            compositor_state: Default::default(),
            can_view_decoration_globals: config.prefer_no_csd,
            primary_selection_disabled: config.clipboard.disable_primary,
            restricted,
            credentials_unknown,
            #[cfg(feature = "agent")]
            hide_agent_seat: crate::agent::hides_agent_seat(&client, &config),
            #[cfg(feature = "agent")]
            agent_client: agent,
        });

        if let Err(err) = self.display_handle.insert_client(client, data) {
            warn!("error inserting client: {err}");
        }
    }

    #[cfg(feature = "dbus")]
    pub fn inhibit_power_key(&mut self) -> anyhow::Result<()> {
        use smithay::reexports::rustix::io::{fcntl_setfd, FdFlags};

        let conn = zbus::blocking::Connection::system()?;

        let message = conn.call_method(
            Some("org.freedesktop.login1"),
            "/org/freedesktop/login1",
            Some("org.freedesktop.login1.Manager"),
            "Inhibit",
            &("handle-power-key", "niri", "Power key handling", "block"),
        )?;

        let fd: zbus::zvariant::OwnedFd = message.body().deserialize()?;

        // Don't leak the fd to child processes.
        if let Err(err) = fcntl_setfd(&fd, FdFlags::CLOEXEC) {
            warn!("error setting CLOEXEC on inhibit fd: {err:?}");
        };

        self.inhibit_power_key_fd = Some(fd);

        Ok(())
    }

    /// Repositions all outputs, optionally adding a new output.
    pub fn reposition_outputs(&mut self, new_output: Option<&Output>) {
        let _span = tracy_client::span!("Niri::reposition_outputs");

        #[derive(Debug)]
        struct Data {
            output: Output,
            name: OutputName,
            position: Option<Point<i32, Logical>>,
            config: Option<niri_config::Position>,
        }

        let config = self.config.borrow();
        let mut outputs = vec![];
        for output in self.global_space.outputs().chain(new_output) {
            let name = output.user_data().get::<OutputName>().unwrap();
            let position = self.global_space.output_geometry(output).map(|geo| geo.loc);
            let config = config.outputs.find(name).and_then(|c| c.position);

            outputs.push(Data {
                output: output.clone(),
                name: name.clone(),
                position,
                config,
            });
        }
        drop(config);

        for Data { output, .. } in &outputs {
            self.global_space.unmap_output(output);
        }

        // Connectors can appear in udev in any order. If we sort by name then we get output
        // positioning that does not depend on the order they appeared.
        //
        // This sorting first compares by make/model/serial so that it is stable regardless of the
        // connector name. However, if make/model/serial is equal or unknown, then it does fall
        // back to comparing the connector name, which should always be unique.
        outputs.sort_unstable_by(|a, b| a.name.compare(&b.name));

        // Place all outputs with explicitly configured position first, then the unconfigured ones.
        outputs.sort_by_key(|d| d.config.is_none());

        trace!(
            "placing outputs in order: {:?}",
            outputs.iter().map(|d| &d.name.connector)
        );

        self.sorted_outputs = outputs
            .iter()
            .map(|Data { output, .. }| output.clone())
            .collect();

        for data in outputs.into_iter() {
            let Data {
                output,
                name,
                position,
                config,
            } = data;

            let size = output_size(&output).to_i32_round();

            let new_position = config
                .map(|pos| Point::from((pos.x, pos.y)))
                .filter(|pos| {
                    // Ensure that the requested position does not overlap any existing output.
                    let target_geom = Rectangle::new(*pos, size);

                    let overlap = self
                        .global_space
                        .outputs()
                        .map(|output| self.global_space.output_geometry(output).unwrap())
                        .find(|geom| geom.overlaps(target_geom));

                    if let Some(overlap) = overlap {
                        warn!(
                            "output {} at x={} y={} sized {}x{} \
                             overlaps an existing output at x={} y={} sized {}x{}, \
                             falling back to automatic placement",
                            name.connector,
                            pos.x,
                            pos.y,
                            size.w,
                            size.h,
                            overlap.loc.x,
                            overlap.loc.y,
                            overlap.size.w,
                            overlap.size.h,
                        );

                        false
                    } else {
                        true
                    }
                })
                .unwrap_or_else(|| {
                    let x = self
                        .global_space
                        .outputs()
                        .map(|output| self.global_space.output_geometry(output).unwrap())
                        .map(|geom| geom.loc.x + geom.size.w)
                        .max()
                        .unwrap_or(0);

                    Point::from((x, 0))
                });

            self.global_space.map_output(&output, new_position);

            // By passing new_output as an Option, rather than mapping it into a bogus location
            // in global_space, we ensure that this branch always runs for it.
            if Some(new_position) != position {
                debug!(
                    "putting output {} at x={} y={}",
                    name.connector, new_position.x, new_position.y
                );
                output.change_current_state(None, None, None, Some(new_position));
                self.ipc_outputs_changed = true;
                self.queue_redraw(&output);
            }
        }
    }

    pub fn add_output(&mut self, output: Output, refresh_interval: Option<Duration>, vrr: bool) {
        let global = output.create_global::<State>(&self.display_handle);

        let name = output.user_data().get::<OutputName>().unwrap();

        let config = self.config.borrow();
        let c = config.outputs.find(name);
        let scale = c
            .and_then(|c| c.scale)
            .map(|s| s.0)
            .or_else(|| winit_scale(&output))
            .unwrap_or_else(|| {
                let size_mm = output.physical_properties().size;
                let resolution = output.current_mode().unwrap().size;
                guess_monitor_scale(size_mm, resolution)
            });
        let scale = closest_representable_scale(scale.clamp(0.1, 10.));

        let mut transform = panel_orientation(&output)
            + c.map(|c| ipc_transform_to_smithay(c.transform))
                .unwrap_or(Transform::Normal);

        let mut backdrop_color = c
            .and_then(|c| c.backdrop_color)
            .unwrap_or(config.overview.backdrop_color)
            .to_array_unpremul();
        backdrop_color[3] = 1.;

        // FIXME: fix winit damage on other transforms.
        if name.connector == "winit" {
            transform = Transform::Flipped180;
        }

        let mut layout_config = c.and_then(|c| c.layout.clone());
        // Support the deprecated non-layout background-color key.
        if let Some(layout) = &mut layout_config {
            if layout.background_color.is_none() {
                layout.background_color = c.and_then(|c| c.background_color);
            }
        }
        drop(config);

        // Set scale and transform before adding to the layout since that will read the output size.
        output.change_current_state(
            None,
            Some(transform),
            Some(output::Scale::Fractional(scale)),
            None,
        );

        self.layout.add_output(output.clone(), layout_config);

        let lock_render_state = if self.is_locked() {
            // We haven't rendered anything yet so it's as good as locked.
            LockRenderState::Locked
        } else {
            LockRenderState::Unlocked
        };

        let size = output_size(&output);
        let state = OutputState {
            global,
            redraw_state: RedrawState::Idle,
            on_demand_vrr_enabled: false,
            unfinished_animations_remain: false,
            frame_clock: FrameClock::new(refresh_interval, vrr),
            last_drm_sequence: None,
            vblank_throttle: VBlankThrottle::new(self.event_loop.clone(), name.connector.clone()),
            frame_callback_sequence: 0,
            backdrop_buffer: SolidColorBuffer::new(size, backdrop_color),
            xray: Xray::new(),
            lock_render_state,
            lock_surface: None,
            lock_color_buffer: SolidColorBuffer::new(size, CLEAR_COLOR_LOCKED),
            screen_transition: None,
            debug_damage_tracker: OutputDamageTracker::from_output(&output),
            blend_description: None,
        };
        let rv = self.output_state.insert(output.clone(), state);
        assert!(rv.is_none(), "output was already tracked");

        // Must be last since it will call queue_redraw(output) which needs things to be filled-in.
        self.reposition_outputs(Some(&output));
    }

    pub fn output_exists(&self, output: &Output) -> bool {
        self.output_state.contains_key(output)
    }

    /// Converts a `WlOutput` to a corresponding `Output` if it exists.
    ///
    /// Compared to raw `Output::from_resource`, this method also verifies that the output still
    /// exists in niri. Right after the output global is disabled, but before it is removed for
    /// good, `Output::from_resource` will succeed, but since niri already forgot the output,
    /// accessing it can cause logic bugs.
    pub fn output_from_resource(&self, wl_output: &WlOutput) -> Option<Output> {
        Output::from_resource(wl_output).filter(|output| self.output_exists(output))
    }

    pub fn remove_output(&mut self, output: &Output) {
        for layer in layer_map_for_output(output).layers() {
            layer.layer_surface().send_close();
        }

        self.layout.remove_output(output);
        self.global_space.unmap_output(output);
        self.reposition_outputs(None);
        self.gamma_control_manager_state.output_removed(output);

        let state = self.output_state.remove(output).unwrap();

        match state.redraw_state {
            RedrawState::Idle => (),
            RedrawState::Queued => (),
            RedrawState::WaitingForVBlank { .. } => (),
            RedrawState::WaitingForEstimatedVBlank(token) => self.event_loop.remove(token),
            RedrawState::WaitingForEstimatedVBlankAndQueued(token) => self.event_loop.remove(token),
        }

        self.stop_casts_for_target(CastTarget::output(output));
        self.screencopy_state.remove_output(output);

        // Disable the output global and remove some time later to give the clients some time to
        // process it.
        let global = state.global;
        self.display_handle.disable_global::<State>(global.clone());
        self.event_loop
            .insert_source(
                Timer::from_duration(Duration::from_secs(10)),
                move |_, _, state| {
                    state
                        .niri
                        .display_handle
                        .remove_global::<State>(global.clone());
                    TimeoutAction::Drop
                },
            )
            .unwrap();

        match mem::take(&mut self.lock_state) {
            LockState::Locking(confirmation) => {
                // We're locking and an output was removed, check if the requirements are now met.
                let all_locked = self
                    .output_state
                    .values()
                    .all(|state| state.lock_render_state == LockRenderState::Locked);

                if all_locked {
                    let lock = confirmation.ext_session_lock().clone();
                    confirmation.lock();
                    self.lock_state = LockState::Locked(lock);
                } else {
                    // Still waiting.
                    self.lock_state = LockState::Locking(confirmation);
                }
            }
            lock_state => {
                self.lock_state = lock_state;
                self.maybe_continue_to_locking();
            }
        }

        if self.screenshot_ui.close() {
            self.cursor_manager
                .set_cursor_image(CursorImageStatus::default_named());
            self.queue_redraw_all();
        }

        #[cfg(feature = "xdp-gnome-screencast")]
        if self.screen_cast_picker.cancel_immediately() {
            self.queue_redraw_all();
        }

        if self.window_mru_ui.output() == Some(output) {
            self.cancel_mru();
        }
    }

    pub fn output_resized(&mut self, output: &Output) {
        let output_size = output_size(output);
        let scale = output.current_scale();
        let transform = output.current_transform();

        {
            let mut layer_map = layer_map_for_output(output);
            for layer in layer_map.layers() {
                layer.with_surfaces(|surface, data| {
                    send_scale_transform(surface, data, scale, transform);
                });

                if let Some(mapped) = self.mapped_layer_surfaces.get_mut(layer) {
                    mapped.update_sizes(output_size, scale.fractional_scale());
                }
            }
            layer_map.arrange();
        }

        self.layout.update_output_size(output);

        if let Some(state) = self.output_state.get_mut(output) {
            state.backdrop_buffer.resize(output_size);

            state.lock_color_buffer.resize(output_size);
            if let Some(lock_surface) = &state.lock_surface {
                configure_lock_surface(lock_surface, output);

                for (popup, _) in PopupManager::popups_for_surface(lock_surface.wl_surface()) {
                    with_surfaces_surface_tree(popup.wl_surface(), |surface, data| {
                        send_scale_transform(surface, data, scale, transform);
                    });
                }
            }
        }

        // If the output size changed with an open screenshot UI, close the screenshot UI.
        if let Some((old_size, old_scale, old_transform)) = self.screenshot_ui.output_size(output) {
            let output_mode = output.current_mode().unwrap();
            let size = transform.transform_size(output_mode.size);
            let scale = output.current_scale().fractional_scale();
            // FIXME: scale changes and transform flips shouldn't matter but they currently do since
            // I haven't quite figured out how to draw the screenshot textures in
            // physical coordinates.
            if old_size != size || old_scale != scale || old_transform != transform {
                self.screenshot_ui.close();
                self.cursor_manager
                    .set_cursor_image(CursorImageStatus::default_named());
                self.queue_redraw_all();
                return;
            }
        }

        self.queue_redraw(output);
    }

    pub fn deactivate_monitors(&mut self, backend: &mut Backend) {
        if !self.monitors_active {
            return;
        }

        self.monitors_active = false;
        backend.set_monitors_active(false);
    }

    pub fn activate_monitors(&mut self, backend: &mut Backend) {
        if self.monitors_active {
            return;
        }

        self.monitors_active = true;
        backend.set_monitors_active(true);

        self.queue_redraw_all();
    }

    pub fn output_under(&self, pos: Point<f64, Logical>) -> Option<(&Output, Point<f64, Logical>)> {
        let output = self.global_space.output_under(pos).next()?;
        let pos_within_output = pos
            - self
                .global_space
                .output_geometry(output)
                .unwrap()
                .loc
                .to_f64();

        Some((output, pos_within_output))
    }

    fn hot_corner_action(
        &self,
        output: &Output,
        pos: Point<f64, Logical>,
    ) -> Option<HotCornerAction> {
        let config = self.config.borrow();
        let hot_corners = output
            .user_data()
            .get::<OutputName>()
            .and_then(|name| config.outputs.find(name))
            .and_then(|c| c.hot_corners)
            .unwrap_or(config.gestures.hot_corners)
            .with_default_corners();

        if hot_corners.off {
            return None;
        }

        // Use size from the ceiled output geometry, since that's what we currently use for pointer
        // motion clamping.
        let geom = self.global_space.output_geometry(output).unwrap();
        let size = geom.size.to_f64();

        let contains = move |corner: Point<f64, Logical>| {
            Rectangle::new(corner, Size::new(1., 1.)).contains(pos)
        };

        if let Some(action) = hot_corners
            .top_right
            .filter(|_| contains(Point::new(size.w - 1., 0.)))
        {
            return Some(action);
        }
        if let Some(action) = hot_corners
            .bottom_left
            .filter(|_| contains(Point::new(0., size.h - 1.)))
        {
            return Some(action);
        }
        if let Some(action) = hot_corners
            .bottom_right
            .filter(|_| contains(Point::new(size.w - 1., size.h - 1.)))
        {
            return Some(action);
        }

        if let Some(action) = hot_corners
            .top_left
            .filter(|_| contains(Point::new(0., 0.)))
        {
            return Some(action);
        }

        None
    }

    pub fn trigger_hot_corner(&mut self, action: HotCornerAction, output: Option<&Output>) {
        match action {
            HotCornerAction::Overview => self.layout.toggle_overview(),
            HotCornerAction::GridOverview => {
                // Without grid-all-monitors, the grid toggles on the active monitor, so make that
                // the monitor whose hot corner was hit.
                if !self.config.borrow().grid_overview.grid_all_monitors {
                    if let Some(output) = output {
                        self.layout.focus_output(output);
                    }
                }
                self.layout.toggle_grid_overview();
            }
        }
    }

    pub fn is_sticky_obscured_under(
        &self,
        output: &Output,
        pos_within_output: Point<f64, Logical>,
    ) -> bool {
        // The ordering here must be consistent with the ordering in render() so that input is
        // consistent with the visuals.

        // Check if some layer-shell surface is on top.
        let layers = layer_map_for_output(output);
        let layer_surface_under = |layer, popup| {
            layers
                .layers_on(layer)
                .rev()
                .find_map(|layer| {
                    let mapped = self.mapped_layer_surfaces.get(layer)?;

                    let mut layer_pos_within_output =
                        layers.layer_geometry(layer).unwrap().loc.to_f64();
                    layer_pos_within_output += mapped.bob_offset();

                    let surface_type = if popup {
                        WindowSurfaceType::POPUP
                    } else {
                        WindowSurfaceType::TOPLEVEL
                    } | WindowSurfaceType::SUBSURFACE;
                    layer.surface_under(pos_within_output - layer_pos_within_output, surface_type)
                })
                .is_some()
        };

        let layer_toplevel_under = |layer| layer_surface_under(layer, false);
        let layer_popup_under = |layer| layer_surface_under(layer, true);

        if layer_popup_under(Layer::Overlay) || layer_toplevel_under(Layer::Overlay) {
            return true;
        }

        let mon = self.layout.monitor_for_output(output).unwrap();
        if mon.render_above_top_layer() {
            return false;
        }

        if self.hot_corner_action(output, pos_within_output).is_some() {
            return true;
        }

        if layer_popup_under(Layer::Top) || layer_toplevel_under(Layer::Top) {
            return true;
        }

        false
    }

    pub fn is_layout_obscured_under(
        &self,
        output: &Output,
        pos_within_output: Point<f64, Logical>,
    ) -> bool {
        if self.layout.is_overview_open() {
            return false;
        }

        let Some(mon) = self.layout.monitor_for_output(output) else {
            return false;
        };

        // A fullscreen window above top layer covers bottom and background popups.
        if mon.render_above_top_layer() {
            return false;
        }

        // Check if some layer-shell surface is on top.
        let layers = layer_map_for_output(output);
        let layer_popup_under = |layer| {
            layers
                .layers_on(layer)
                .rev()
                .find_map(|layer_surface| {
                    let mapped = self.mapped_layer_surfaces.get(layer_surface)?;
                    if mapped.place_within_backdrop() {
                        return None;
                    }

                    let mut layer_pos_within_output =
                        layers.layer_geometry(layer_surface).unwrap().loc.to_f64();
                    layer_pos_within_output += mapped.bob_offset();

                    // Background and bottom layers move together with the workspaces.
                    let (_, geo) = mon.workspace_under(pos_within_output)?;
                    layer_pos_within_output += geo.loc;

                    let surface_type = WindowSurfaceType::POPUP | WindowSurfaceType::SUBSURFACE;
                    layer_surface
                        .surface_under(pos_within_output - layer_pos_within_output, surface_type)
                })
                .is_some()
        };

        if layer_popup_under(Layer::Bottom) || layer_popup_under(Layer::Background) {
            return true;
        }

        false
    }

    /// Returns the workspace under the position to be activated.
    ///
    /// The return value is an output and a workspace index on it.
    pub fn workspace_under(
        &self,
        extended_bounds: bool,
        pos: Point<f64, Logical>,
    ) -> Option<(Output, &Workspace<Mapped>)> {
        if self.exit_confirm_dialog.is_open()
            || self.is_locked()
            || self.screenshot_ui.is_open()
            || self.screen_cast_picker_is_visible()
        {
            return None;
        }

        let (output, pos_within_output) = self.output_under(pos)?;

        if self.is_sticky_obscured_under(output, pos_within_output) {
            return None;
        }

        if self.is_layout_obscured_under(output, pos_within_output) {
            return None;
        }

        let ws = self
            .layout
            .workspace_under(extended_bounds, output, pos_within_output)?;
        Some((output.clone(), ws))
    }

    pub fn workspace_under_cursor(
        &self,
        extended_bounds: bool,
    ) -> Option<(Output, &Workspace<Mapped>)> {
        let pos = self.seat.get_pointer().unwrap().current_location();
        self.workspace_under(extended_bounds, pos)
    }

    /// Returns the window under the position to be activated.
    ///
    /// The cursor may be inside the window's activation region, but not within the window's input
    /// region.
    pub fn window_under(&self, pos: Point<f64, Logical>) -> Option<&Mapped> {
        if self.exit_confirm_dialog.is_open()
            || self.is_locked()
            || self.screenshot_ui.is_open()
            || self.screen_cast_picker_is_visible()
            || self.window_mru_ui.is_open()
        {
            return None;
        }

        let (output, pos_within_output) = self.output_under(pos)?;

        if self.is_sticky_obscured_under(output, pos_within_output) {
            return None;
        }

        if let Some((window, _loc)) = self
            .layout
            .interactive_moved_window_under(output, pos_within_output)
        {
            return Some(window);
        }

        if self.is_layout_obscured_under(output, pos_within_output) {
            return None;
        }

        let (window, _loc) = self.layout.window_under(output, pos_within_output)?;
        Some(window)
    }

    /// Returns the window under the cursor to be activated.
    ///
    /// The cursor may be inside the window's activation region, but not within the window's input
    /// region.
    pub fn window_under_cursor(&self) -> Option<&Mapped> {
        let pos = self.seat.get_pointer().unwrap().current_location();
        self.window_under(pos)
    }

    /// Returns contents under the given point.
    ///
    /// We don't have a proper global space for all windows, so this function converts window
    /// locations to global space according to where they are rendered.
    ///
    /// This function does not take pointer or touch grabs into account.
    pub fn contents_under(&self, pos: Point<f64, Logical>) -> PointContents {
        let mut rv = PointContents::default();

        let Some((output, pos_within_output)) = self.output_under(pos) else {
            return rv;
        };
        rv.output = Some(output.clone());
        let output_pos_in_global_space = self.global_space.output_geometry(output).unwrap().loc;

        // The ordering here must be consistent with the ordering in render() so that input is
        // consistent with the visuals.

        if self.exit_confirm_dialog.is_open() {
            return rv;
        } else if self.is_locked() {
            // Include some layer surfaces on the lock screen, e.g. an on-screen keyboard.
            let layer_map = layer_map_for_output(output);
            let layer_under = |layer, surface_type| {
                self.lock_screen_layers(&layer_map, layer)
                    .find_map(|(mapped, geo)| {
                        let mut layer_pos_within_output = geo.loc.to_f64();
                        layer_pos_within_output += mapped.bob_offset();

                        mapped
                            .surface()
                            .surface_under(
                                pos_within_output - layer_pos_within_output,
                                surface_type,
                            )
                            .map(|(surface, pos_within_layer)| {
                                let pos = pos_within_layer.to_f64() + layer_pos_within_output;
                                (
                                    (surface, pos + output_pos_in_global_space.to_f64()),
                                    mapped.surface().clone(),
                                )
                            })
                    })
            };
            let popup = WindowSurfaceType::POPUP | WindowSurfaceType::SUBSURFACE;
            let toplevel = WindowSurfaceType::TOPLEVEL | WindowSurfaceType::SUBSURFACE;
            let layer_under = layer_under(Layer::Overlay, popup)
                .or_else(|| layer_under(Layer::Overlay, toplevel))
                .or_else(|| layer_under(Layer::Top, popup))
                .or_else(|| layer_under(Layer::Top, toplevel));
            drop(layer_map);

            if let Some((surface, layer)) = layer_under {
                rv.surface = Some(surface);
                rv.layer = Some(layer);
                return rv;
            }

            let Some(state) = self.output_state.get(output) else {
                return rv;
            };
            let Some(surface) = state.lock_surface.as_ref() else {
                return rv;
            };
            let surface = surface.wl_surface();
            let location = Point::new(0, 0);

            // Check the popups (e.g. an IME popup).
            for (popup, offset) in PopupManager::popups_for_surface(surface) {
                let surface = popup.wl_surface();
                let popup_geo = popup.geometry();
                let surface_loc = location + offset - popup_geo.loc;

                if let Some((surface, pos_within_output)) = under_from_surface_tree(
                    surface,
                    pos_within_output,
                    surface_loc,
                    WindowSurfaceType::ALL,
                ) {
                    rv.surface = Some((
                        surface,
                        (pos_within_output + output_pos_in_global_space).to_f64(),
                    ));
                    return rv;
                }
            }

            rv.surface = under_from_surface_tree(
                surface,
                pos_within_output,
                location,
                WindowSurfaceType::ALL,
            )
            .map(|(surface, pos_within_output)| {
                (
                    surface,
                    (pos_within_output + output_pos_in_global_space).to_f64(),
                )
            });

            return rv;
        }

        if self.screenshot_ui.is_open()
            || self.screen_cast_picker_is_visible()
            || self.window_mru_ui.is_open()
        {
            return rv;
        }

        let layers = layer_map_for_output(output);
        let layer_surface_under = |layer, popup| {
            layers
                .layers_on(layer)
                .rev()
                .find_map(|layer_surface| {
                    let mapped = self.mapped_layer_surfaces.get(layer_surface)?;
                    if mapped.place_within_backdrop() {
                        return None;
                    }

                    let mut layer_pos_within_output =
                        layers.layer_geometry(layer_surface).unwrap().loc.to_f64();
                    layer_pos_within_output += mapped.bob_offset();

                    // Background and bottom layers move together with the workspaces.
                    if matches!(layer, Layer::Background | Layer::Bottom) {
                        let mon = self.layout.monitor_for_output(output)?;
                        let (_, geo) = mon.workspace_under(pos_within_output)?;
                        layer_pos_within_output += geo.loc;
                        // Don't need to deal with zoom here because in the overview background and
                        // bottom layers don't receive input.
                    }

                    let surface_type = if popup {
                        WindowSurfaceType::POPUP
                    } else {
                        WindowSurfaceType::TOPLEVEL
                    } | WindowSurfaceType::SUBSURFACE;

                    layer_surface
                        .surface_under(pos_within_output - layer_pos_within_output, surface_type)
                        .map(|(surface, pos_within_layer)| {
                            (
                                (surface, pos_within_layer.to_f64() + layer_pos_within_output),
                                layer_surface,
                            )
                        })
                })
                .map(|(s, l)| (Some(s), (None, Some(l.clone()))))
        };

        let layer_toplevel_under = |layer| layer_surface_under(layer, false);
        let layer_popup_under = |layer| layer_surface_under(layer, true);

        let mapped_hit_data = |(mapped, hit): (&Mapped, HitType)| {
            let window = &mapped.window;
            let surface_and_pos = if let HitType::Input { win_pos } = hit {
                let win_pos_within_output = win_pos;
                window
                    .surface_under(
                        pos_within_output - win_pos_within_output,
                        WindowSurfaceType::ALL,
                    )
                    .map(|(s, pos_within_window)| {
                        (s, pos_within_window.to_f64() + win_pos_within_output)
                    })
            } else {
                None
            };
            (surface_and_pos, (Some((window.clone(), hit)), None))
        };

        let interactive_moved_window_under = || {
            self.layout
                .interactive_moved_window_under(output, pos_within_output)
                .map(mapped_hit_data)
        };
        let window_under = || {
            self.layout
                .window_under(output, pos_within_output)
                .map(mapped_hit_data)
        };

        let mon = self.layout.monitor_for_output(output).unwrap();

        let mut under =
            layer_popup_under(Layer::Overlay).or_else(|| layer_toplevel_under(Layer::Overlay));

        let is_overview_open = self.layout.is_overview_open();

        // When rendering above the top layer, we put the regular monitor elements first.
        // Otherwise, we will render all layer-shell pop-ups and the top layer on top.
        if mon.render_above_top_layer() {
            under = under
                .or_else(interactive_moved_window_under)
                .or_else(window_under)
                .or_else(|| layer_toplevel_under(Layer::Background));
        } else {
            if let Some(action) = self.hot_corner_action(output, pos_within_output) {
                rv.overview = is_overview_open;
                rv.hot_corner = Some(action);
                return rv;
            }

            under = under
                .or_else(|| layer_popup_under(Layer::Top))
                .or_else(|| layer_toplevel_under(Layer::Top));

            if is_overview_open && under.is_none() {
                rv.overview = true;
            }

            under = under.or_else(interactive_moved_window_under);

            if !is_overview_open {
                under = under
                    .or_else(|| layer_popup_under(Layer::Bottom))
                    .or_else(|| layer_popup_under(Layer::Background));
            }

            under = under.or_else(window_under);

            if !is_overview_open {
                under = under
                    .or_else(|| layer_toplevel_under(Layer::Bottom))
                    .or_else(|| layer_toplevel_under(Layer::Background));
            }
        }

        let Some((mut surface_and_pos, (window, layer))) = under else {
            return rv;
        };

        if let Some((_, surface_pos)) = &mut surface_and_pos {
            *surface_pos += output_pos_in_global_space.to_f64();
        }

        rv.surface = surface_and_pos;
        rv.window = window;
        rv.layer = layer;
        rv
    }

    pub fn output_under_cursor(&self) -> Option<Output> {
        let pos = self.seat.get_pointer().unwrap().current_location();
        self.global_space.output_under(pos).next().cloned()
    }

    /// Returns the output that pointer motion from `pos` must stay within, because the focused
    /// window on it is fullscreen (`confine-mouse-to-fullscreen`).
    pub fn fullscreen_output_confining_pointer(&self, pos: Point<f64, Logical>) -> Option<Output> {
        if !self.config.borrow().input.confine_mouse_to_fullscreen {
            return None;
        }

        // Compositor UIs and the lock screen may need the pointer on other outputs.
        if self.is_locked()
            || self.screenshot_ui.is_open()
            || self.screen_cast_picker_is_visible()
            || self.exit_confirm_dialog.is_open()
            || self.window_mru_ui.is_open()
        {
            return None;
        }

        let output = self.global_space.output_under(pos).next()?;
        if self.layout.active_output() != Some(output) {
            return None;
        }

        // A floating window focused above the fullscreen one lets the pointer go.
        if !self
            .layout
            .focus()
            .is_some_and(|win| win.sizing_mode().is_fullscreen())
        {
            return None;
        }

        // This is the same check that puts the fullscreen window above the top layer: its column
        // is active and the view is stationary, outside the overview and the grid overview.
        let mon = self.layout.monitor_for_output(output)?;
        mon.render_above_top_layer().then(|| output.clone())
    }

    pub fn output_left_of(&self, current: &Output) -> Option<Output> {
        let current_geo = self.global_space.output_geometry(current)?;
        let extended_geo = Rectangle::new(
            Point::from((i32::MIN / 2, current_geo.loc.y)),
            Size::from((i32::MAX, current_geo.size.h)),
        );

        self.global_space
            .outputs()
            .map(|output| (output, self.global_space.output_geometry(output).unwrap()))
            .filter(|(_, geo)| center(*geo).x < center(current_geo).x && geo.overlaps(extended_geo))
            .min_by_key(|(_, geo)| center(current_geo).x - center(*geo).x)
            .map(|(output, _)| output)
            .cloned()
    }

    pub fn output_right_of(&self, current: &Output) -> Option<Output> {
        let current_geo = self.global_space.output_geometry(current)?;
        let extended_geo = Rectangle::new(
            Point::from((i32::MIN / 2, current_geo.loc.y)),
            Size::from((i32::MAX, current_geo.size.h)),
        );

        self.global_space
            .outputs()
            .map(|output| (output, self.global_space.output_geometry(output).unwrap()))
            .filter(|(_, geo)| center(*geo).x > center(current_geo).x && geo.overlaps(extended_geo))
            .min_by_key(|(_, geo)| center(*geo).x - center(current_geo).x)
            .map(|(output, _)| output)
            .cloned()
    }

    pub fn output_up_of(&self, current: &Output) -> Option<Output> {
        let current_geo = self.global_space.output_geometry(current)?;
        let extended_geo = Rectangle::new(
            Point::from((current_geo.loc.x, i32::MIN / 2)),
            Size::from((current_geo.size.w, i32::MAX)),
        );

        self.global_space
            .outputs()
            .map(|output| (output, self.global_space.output_geometry(output).unwrap()))
            .filter(|(_, geo)| center(*geo).y < center(current_geo).y && geo.overlaps(extended_geo))
            .min_by_key(|(_, geo)| center(current_geo).y - center(*geo).y)
            .map(|(output, _)| output)
            .cloned()
    }

    pub fn output_down_of(&self, current: &Output) -> Option<Output> {
        let current_geo = self.global_space.output_geometry(current)?;
        let extended_geo = Rectangle::new(
            Point::from((current_geo.loc.x, i32::MIN / 2)),
            Size::from((current_geo.size.w, i32::MAX)),
        );

        self.global_space
            .outputs()
            .map(|output| (output, self.global_space.output_geometry(output).unwrap()))
            .filter(|(_, geo)| center(*geo).y > center(current_geo).y && geo.overlaps(extended_geo))
            .min_by_key(|(_, geo)| center(*geo).y - center(current_geo).y)
            .map(|(output, _)| output)
            .cloned()
    }

    pub fn output_previous_of(&self, current: &Output) -> Option<Output> {
        self.sorted_outputs
            .iter()
            .rev()
            .skip_while(|&output| output != current)
            .nth(1)
            .or(self.sorted_outputs.last())
            .filter(|&output| output != current)
            .cloned()
    }

    pub fn output_next_of(&self, current: &Output) -> Option<Output> {
        self.sorted_outputs
            .iter()
            .skip_while(|&output| output != current)
            .nth(1)
            .or(self.sorted_outputs.first())
            .filter(|&output| output != current)
            .cloned()
    }

    pub fn output_left(&self) -> Option<Output> {
        let active = self.layout.active_output()?;
        self.output_left_of(active)
    }

    pub fn output_right(&self) -> Option<Output> {
        let active = self.layout.active_output()?;
        self.output_right_of(active)
    }

    pub fn output_up(&self) -> Option<Output> {
        let active = self.layout.active_output()?;
        self.output_up_of(active)
    }

    pub fn output_down(&self) -> Option<Output> {
        let active = self.layout.active_output()?;
        self.output_down_of(active)
    }

    pub fn output_previous(&self) -> Option<Output> {
        let active = self.layout.active_output()?;
        self.output_previous_of(active)
    }

    pub fn output_next(&self) -> Option<Output> {
        let active = self.layout.active_output()?;
        self.output_next_of(active)
    }

    pub fn find_output_and_workspace_index(
        &self,
        workspace_reference: WorkspaceReference,
    ) -> Option<(Option<Output>, usize)> {
        let (target_workspace_index, target_workspace) = match workspace_reference {
            WorkspaceReference::Index(index) => {
                return Some((None, index.saturating_sub(1) as usize));
            }
            WorkspaceReference::Name(name) => self.layout.find_workspace_by_name(&name)?,
            WorkspaceReference::Id(id) => {
                let id = WorkspaceId::specific(id);
                self.layout.find_workspace_by_id(id)?
            }
        };

        let target_output = target_workspace.current_output();
        Some((target_output.cloned(), target_workspace_index))
    }

    pub fn find_window_by_id(&self, id: MappedId) -> Option<Window> {
        self.layout
            .windows()
            .find(|(_, m)| m.id() == id)
            .map(|(_, m)| m.window.clone())
    }

    pub fn find_mapped_output_by_id(&self, id: MappedId) -> Option<(&Mapped, Option<&Output>)> {
        let (mon, mapped) = self.layout.windows().find(|(_, m)| m.id() == id)?;
        Some((mapped, mon.map(|mon| mon.output())))
    }

    pub fn output_for_tablet(&self) -> Option<&Output> {
        let config = self.config.borrow();
        if config.input.tablet.map_to_focused_output {
            self.layout.active_output()
        } else {
            let map_to_output = config.input.tablet.map_to_output.as_ref();
            map_to_output.and_then(|name| self.output_by_name_match(name))
        }
    }

    pub fn output_for_touch(&self) -> Option<&Output> {
        let config = self.config.borrow();
        let map_to_output = config.input.touch.map_to_output.as_ref();
        map_to_output
            .and_then(|name| self.output_by_name_match(name))
            .or_else(|| self.global_space.outputs().next())
    }

    pub fn output_by_name_match(&self, target: &str) -> Option<&Output> {
        self.global_space
            .outputs()
            .find(|output| output_matches_name(output, target))
    }

    pub fn output_for_root(&self, root: &WlSurface) -> Option<&Output> {
        // Check the main layout.
        let win_out = self.layout.find_window_and_output(root);
        let layout_output = win_out.map(|(_, output)| output);
        if let Some(output) = layout_output {
            return output;
        }

        // Check layer-shell and ext-session-lock.
        let has_surface = |o: &&Output| {
            self.output_state[o]
                .lock_surface
                .as_ref()
                .is_some_and(|s| s.wl_surface() == root)
                || layer_map_for_output(o)
                    .layer_for_surface(root, WindowSurfaceType::TOPLEVEL)
                    .is_some()
        };
        self.layout.outputs().find(has_surface)
    }

    pub fn for_each_output_surface(
        &self,
        output: &Output,
        mut f: impl FnMut(&WlSurface, &SurfaceData),
    ) {
        let Some(output_state) = self.output_state.get(output) else {
            return;
        };

        for mapped in self.layout.windows_for_output(output) {
            mapped
                .window
                .with_surfaces(|surface, states| f(surface, states));
        }

        for surface in layer_map_for_output(output).layers() {
            surface.with_surfaces(|surface, states| f(surface, states));
        }

        if let Some(surface) = &output_state.lock_surface {
            with_surfaces_surface_tree(surface.wl_surface(), |surface, states| {
                f(surface, states);
            });
        }

        if let Some(surface) = self.dnd_icon.as_ref().map(|icon| &icon.surface) {
            with_surfaces_surface_tree(surface, |surface, states| f(surface, states));
        }

        if let CursorImageStatus::Surface(surface) = self.cursor_manager.cursor_image() {
            with_surfaces_surface_tree(surface, |surface, states| f(surface, states));
        }
    }

    pub fn get_fifo_barriers(&self, output: &Output) -> Vec<(Barrier, Client)> {
        let mut barriers = Vec::new();

        self.for_each_output_surface(output, |surface, states| {
            if !states.cached_state.has::<FifoBarrierCachedState>() {
                return;
            }

            let primary_scanout_output = surface_primary_scanout_output(surface, states);
            if primary_scanout_output.as_ref().is_some_and(|o| o != output) {
                return;
            }

            let fifo_barrier = states
                .cached_state
                .get::<FifoBarrierCachedState>()
                .current()
                .barrier
                .clone();

            if let Some(fifo_barrier) = fifo_barrier {
                if !fifo_barrier.is_signaled() {
                    if let Some(client) = surface.client() {
                        barriers.push((fifo_barrier, client));
                    }
                }
            }
        });

        barriers
    }

    pub fn signal_fifo(&self, output: &Output) {
        let tx = self.blocker_cleared_tx.clone();

        self.for_each_output_surface(output, |surface, states| {
            if !states.cached_state.has::<FifoBarrierCachedState>() {
                return;
            }

            let primary_scanout_output = surface_primary_scanout_output(surface, states);
            if primary_scanout_output.as_ref().is_some_and(|o| o != output) {
                return;
            }

            Self::signal_fifo_surface(surface, states, &tx);
        });

        self.signal_fifo_unmapped();
    }

    pub fn signal_fifo_unmapped(&self) {
        let tx = self.blocker_cleared_tx.clone();

        for unmapped in self.unmapped_windows.values() {
            unmapped.window.with_surfaces(|surface, states| {
                if states.cached_state.has::<FifoBarrierCachedState>() {
                    Self::signal_fifo_surface(surface, states, &tx);
                }
            });
        }
    }

    fn signal_fifo_surface(surface: &WlSurface, states: &SurfaceData, tx: &Sender<Client>) {
        let fifo_barrier = states
            .cached_state
            .get::<FifoBarrierCachedState>()
            .current()
            .barrier
            .take();

        if let Some(fifo_barrier) = fifo_barrier {
            fifo_barrier.signal();
            if let Some(client) = surface.client() {
                let _ = tx.send(client);
            }
        }
    }

    pub fn lock_surface_focus(&self) -> Option<WlSurface> {
        let output_under_cursor = self.output_under_cursor();
        let output = output_under_cursor
            .as_ref()
            .or_else(|| self.layout.active_output())
            .or_else(|| self.global_space.outputs().next())?;

        let state = self.output_state.get(output)?;
        state.lock_surface.as_ref().map(|s| s.wl_surface()).cloned()
    }

    pub fn pointer_motion_absolute_shake(
        &mut self,
        pos: smithay::utils::Point<f64, smithay::utils::Logical>,
    ) {
        let (hold_duration_ms, threshold, is_off, grow, grow_speed, zoom_factor) =
            if let Some(shake_conf) = self.config.borrow().cursor.shake_to_enlarge.as_ref() {
                (
                    shake_conf.hold_duration_ms,
                    shake_conf.threshold,
                    shake_conf.off,
                    shake_conf.grow,
                    shake_conf.grow_speed,
                    shake_conf.zoom_factor,
                )
            } else {
                return;
            };

        if is_off {
            return;
        }

        let now = std::time::Instant::now();
        let distance = if let Some(last_pos) = self.pointer_last_position {
            let dx = pos.x - last_pos.x;
            let dy = pos.y - last_pos.y;
            (dx * dx + dy * dy).sqrt()
        } else {
            0.0
        };

        if let Some(last_time) = self.pointer_last_time {
            let dt = now.duration_since(last_time).as_secs_f64();
            // Decay energy: half-life of ~0.23 seconds
            let decay = (-dt * 3.0).exp();
            self.pointer_shake_energy *= decay;
        }
        self.pointer_shake_energy += distance;
        self.pointer_last_time = Some(now);
        self.pointer_last_position = Some(pos);

        let effective_threshold = threshold.max(1.0);
        let growing = self.pointer_shake_energy > effective_threshold;
        if growing {
            let already_enlarged = self
                .pointer_enlarged_until
                .map(|t| now < t)
                .unwrap_or(false);

            if grow && already_enlarged {
                // Grow the cursor further while continuing to shake.
                // Cap at 30x to stay within the PipeWire cursor bitmap (1024×1024).
                self.pointer_grow_zoom = (self.pointer_grow_zoom + grow_speed).min(30.0);
            } else {
                // Reset to base zoom factor on initial trigger.
                self.pointer_grow_zoom = zoom_factor;
            }

            self.pointer_enlarged_until =
                Some(now + std::time::Duration::from_millis(hold_duration_ms as u64));
        }

        self.update_pointer_scale_animation(growing);
    }

    pub fn update_pointer_scale_animation(&mut self, growing: bool) {
        let (zoom_factor, is_off) =
            if let Some(shake_conf) = self.config.borrow().cursor.shake_to_enlarge.as_ref() {
                (shake_conf.zoom_factor, shake_conf.off)
            } else {
                return;
            };

        if is_off {
            return;
        }

        let now = std::time::Instant::now();
        let enlarged = self
            .pointer_enlarged_until
            .map(|t| now < t)
            .unwrap_or(false);
        let current_scale = self
            .pointer_scale_animation
            .as_ref()
            .map(|a| a.value())
            .unwrap_or(1.0);

        let target_scale = if enlarged {
            if growing {
                self.pointer_grow_zoom.max(zoom_factor)
            } else {
                current_scale
            }
        } else {
            1.0
        };

        if self.pointer_scale_animation.is_none()
            || (self.pointer_scale_animation.as_ref().unwrap().to() - target_scale).abs() > 0.01
        {
            if target_scale != 1.0 || current_scale != 1.0 {
                let anim_config = niri_config::Animation {
                    off: false,
                    kind: self.config.borrow().animations.cursor_enlarge.0.kind,
                };
                let anim = crate::animation::Animation::new(
                    self.clock.clone(),
                    current_scale,
                    target_scale,
                    0.0,
                    anim_config,
                );
                self.pointer_scale_animation = Some(anim);
                self.queue_redraw_all();
            }
        }
    }

    pub fn toggle_magnifier(&mut self) {
        let (off, zoom_factor, anim_config) = {
            let config = self.config.borrow();
            (
                config.magnifier.off,
                config.magnifier.zoom_factor,
                config.animations.magnifier.0,
            )
        };
        if off {
            return;
        }
        self.magnifier_active = !self.magnifier_active;

        if self.magnifier_active {
            *self.magnifier_center.borrow_mut() = None;
        }

        let from = self.magnifier_animation.as_ref().map_or(
            if self.magnifier_active {
                1.
            } else {
                self.magnifier_zoom
            },
            |a| a.value(),
        );
        let to = if self.magnifier_active {
            self.magnifier_zoom = zoom_factor;
            self.magnifier_zoom
        } else {
            1.
        };

        self.magnifier_animation = Some(crate::animation::Animation::new(
            self.clock.clone(),
            from,
            to,
            0.,
            anim_config,
        ));
        self.queue_redraw_all();
    }

    pub fn update_magnifier_animation(&mut self) {
        if let Some(anim) = &self.magnifier_animation {
            if anim.is_done() {
                self.magnifier_animation = None;
            }
        }
        if let Some(anim) = &self.magnifier_center_anim {
            if anim.is_done() {
                self.magnifier_center_anim = None;
            }
        }
    }

    pub fn adjust_magnifier_zoom(&mut self, delta: f64) {
        let off = {
            let config = self.config.borrow();
            config.magnifier.off
        };
        if off {
            return;
        }

        if !self.magnifier_active {
            self.magnifier_active = true;
            self.magnifier_zoom = 1.0;
            *self.magnifier_center.borrow_mut() = None;
        }

        self.magnifier_zoom = (self.magnifier_zoom + delta).clamp(1.0, 10.0);
        if self.magnifier_zoom <= 1.0 {
            self.magnifier_active = false;
            self.magnifier_zoom = 1.0;
        }

        self.magnifier_animation = None;
        self.queue_redraw_all();
    }

    pub fn can_drag_magnifier_center(&self) -> bool {
        let config = self.config.borrow();
        self.magnifier_active
            && !self.magnifier_capture.get()
            && !config.magnifier.off
            && !config.magnifier.track_cursor
            && self.magnifier_zoom > 1.0
    }

    pub fn begin_magnifier_center_drag(
        &mut self,
        location: Point<f64, Logical>,
    ) -> Option<(Output, Point<i32, Physical>)> {
        if !self.can_drag_magnifier_center() {
            return None;
        }

        {
            let borrowed = self.magnifier_center.borrow();
            if let Some((weak, center)) = borrowed.as_ref() {
                let output = weak.upgrade()?;
                let output_geo = self.global_space.output_geometry(&output)?;
                if output_geo.to_f64().contains(location) {
                    // Grab the view where it is shown, even halfway through a move.
                    let center = self.shown_magnifier_center(&output, *center);
                    return Some((output, center));
                }

                return None;
            }
        }

        let Some((output, pos_within_output)) = self.output_under(location) else {
            return None;
        };
        let output = output.clone();
        let output_scale = Scale::from(output.current_scale().fractional_scale());
        let center = pos_within_output.to_physical_precise_round(output_scale);

        *self.magnifier_center.borrow_mut() = Some((output.downgrade(), center));
        Some((output, center))
    }

    pub fn set_magnifier_center(&mut self, output: &Output, center: Point<i32, Physical>) -> bool {
        if !self.can_drag_magnifier_center() {
            return false;
        }

        let center = self.clamp_magnifier_center_to_output(output, center);
        *self.magnifier_center.borrow_mut() = Some((output.downgrade(), center));
        self.magnifier_center_anim = None;
        self.queue_redraw(&output);
        true
    }

    /// Moves the locked magnifier center by `dx` and `dy` steps.
    pub fn move_magnifier_center(&mut self, dx: f64, dy: f64) {
        if !self.can_drag_magnifier_center() {
            return;
        }

        let locked = self
            .magnifier_center
            .borrow()
            .as_ref()
            .and_then(|(weak, center)| Some((weak.upgrade()?, *center)));
        let (output, center) = match locked {
            Some(locked) => locked,
            None => {
                // The center locks on the first magnified frame. If that frame hasn't happened
                // yet, start from the pointer, like compute_magnifier_params() would.
                let pointer_pos = self
                    .tablet_cursor_location
                    .unwrap_or_else(|| self.seat.get_pointer().unwrap().current_location());
                let Some((output, pos_within_output)) = self.output_under(pointer_pos) else {
                    return;
                };
                let output_scale = Scale::from(output.current_scale().fractional_scale());
                let center = pos_within_output.to_physical_precise_round(output_scale);
                (output.clone(), center)
            }
        };

        let size = output.current_mode().unwrap().size;
        let size = output.current_transform().transform_size(size);
        let zoom = self.magnifier_zoom;
        let step = self.config.borrow().magnifier.move_step;
        let delta = Point::<f64, Physical>::from((
            dx * magnifier_move_step(size.w, zoom, step),
            dy * magnifier_move_step(size.h, zoom, step),
        ));
        let target = (center.to_f64() + delta).to_i32_round();
        let target = self.clamp_magnifier_center_to_output(&output, target);

        // Continue from where the view is shown, at its current speed, so that the steps of a
        // held key chain into one smooth movement.
        let (from, velocity) = match &self.magnifier_center_anim {
            Some(anim) if anim.heads_to(&output, center) => (anim.value(), anim.current_velocity()),
            _ => (center.to_f64(), Point::default()),
        };
        let config = self.config.borrow().animations.magnifier.0;
        let anim = |from, to: i32, velocity| {
            Animation::new(self.clock.clone(), from, f64::from(to), velocity, config)
        };
        self.magnifier_center_anim = Some(MagnifierCenterAnim {
            output: output.downgrade(),
            x: anim(from.x, target.x, velocity.x),
            y: anim(from.y, target.y, velocity.y),
        });

        *self.magnifier_center.borrow_mut() = Some((output.downgrade(), target));
        self.queue_redraw(&output);
    }

    /// Returns where the magnifier shows the locked `center` of `output`, which differs from it
    /// while the center is moving.
    fn shown_magnifier_center(
        &self,
        output: &Output,
        center: Point<i32, Physical>,
    ) -> Point<i32, Physical> {
        let shown = match &self.magnifier_center_anim {
            Some(anim) if anim.heads_to(output, center) => anim.value().to_i32_round(),
            _ => center,
        };
        self.clamp_magnifier_center_to_output(output, shown)
    }

    fn clamp_magnifier_center_to_output(
        &self,
        output: &Output,
        center: Point<i32, Physical>,
    ) -> Point<i32, Physical> {
        let size = output.current_mode().unwrap().size;
        let size = output.current_transform().transform_size(size);
        let max_x = (size.w - 1).max(0);
        let max_y = (size.h - 1).max(0);

        Point::from((center.x.clamp(0, max_x), center.y.clamp(0, max_y)))
    }

    fn reconcile_magnifier_config(
        &mut self,
        was_off: bool,
        was_zoom: f64,
        now_off: bool,
        now_zoom: f64,
    ) {
        if !was_off && now_off && self.magnifier_active {
            self.magnifier_active = false;
            self.magnifier_animation = None;
            *self.magnifier_center.borrow_mut() = None;
            self.queue_redraw_all();
        }

        if self.magnifier_active && (now_zoom - was_zoom).abs() > f64::EPSILON {
            self.magnifier_zoom = now_zoom;
            self.magnifier_animation = None;
            self.queue_redraw_all();
        }
    }

    fn reconcile_shake_config(&mut self, was_off: bool, now_off: bool) {
        if !was_off && now_off {
            self.pointer_scale_animation = None;
            self.pointer_enlarged_until = None;
            self.pointer_grow_zoom = 1.0;
            self.pointer_shake_energy = 0.0;
            self.queue_redraw_all();
        }
    }

    /// Schedules an immediate redraw on all outputs if one is not already scheduled.
    pub fn queue_redraw_all(&mut self) {
        for state in self.output_state.values_mut() {
            state.redraw_state = mem::take(&mut state.redraw_state).queue_redraw();
        }
    }

    /// Schedules an immediate redraw if one is not already scheduled.
    pub fn queue_redraw(&mut self, output: &Output) {
        #[cfg(feature = "xdp-gnome-screencast")]
        let picker_host = self.screen_cast_picker.preview_host_for_source(output);

        let state = self.output_state.get_mut(output).unwrap();
        state.redraw_state = mem::take(&mut state.redraw_state).queue_redraw();

        #[cfg(feature = "xdp-gnome-screencast")]
        if let Some(host) = picker_host {
            if let Some(state) = self.output_state.get_mut(&host) {
                state.redraw_state = mem::take(&mut state.redraw_state).queue_redraw();
            }
        }
    }

    pub fn redraw_queued_outputs(&mut self, backend: &mut Backend) {
        let _span = tracy_client::span!("Niri::redraw_queued_outputs");

        while let Some((output, _)) = self.output_state.iter().find(|(_, state)| {
            matches!(
                state.redraw_state,
                RedrawState::Queued | RedrawState::WaitingForEstimatedVBlankAndQueued(_)
            )
        }) {
            trace!("redrawing output");
            let output = output.clone();
            self.redraw(backend, &output);

            let state = self.output_state.get(&output).unwrap();
            if matches!(state.redraw_state, RedrawState::Idle) {
                self.signal_fifo(&output);
            }
        }
    }

    pub fn render_pointer<R: NiriRenderer>(
        &self,
        renderer: &mut R,
        output: &Output,
        push: &mut dyn FnMut(PointerRenderElements<R>),
    ) {
        let _span = tracy_client::span!("Niri::render_pointer");
        let output_scale = output.current_scale();
        let output_pos = self.global_space.output_geometry(output).unwrap().loc;

        // Check whether we need to draw the tablet cursor or the regular cursor.
        let mut pointer_pos = self
            .tablet_cursor_location
            .unwrap_or_else(|| self.seat.get_pointer().unwrap().current_location());
        pointer_pos -= output_pos.to_f64();

        // When magnifier's scale-cursor is disabled, pre-transform the cursor
        // position so it moves correctly without RescaleElement wrapping.
        // Skip when capturing screenshots (magnifier is disabled for the capture).
        {
            let config = self.config.borrow();
            if !config.magnifier.scale_cursor
                && !config.magnifier.off
                && !self.magnifier_capture.get()
            {
                drop(config);
                if let Some((zoom, center)) = self.compute_magnifier_params(output) {
                    let output_scale_f = output_scale.fractional_scale();
                    let center_logical = center.to_f64().to_logical(output_scale_f);
                    let cx = center_logical.x;
                    let cy = center_logical.y;
                    pointer_pos.x = cx + (pointer_pos.x - cx) * zoom;
                    pointer_pos.y = cy + (pointer_pos.y - cy) * zoom;
                }
            }
        }

        // Get the render cursor to draw.
        // When shake-to-enlarge is active, load a larger cursor image so the
        // RescaleRenderElement downscales rather than upscales, avoiding blur.
        let output_int_scale = output_scale.integer_scale();
        let load_mult = self
            .pointer_scale_animation
            .as_ref()
            .map(|a| a.value())
            .filter(|z| (*z - 1.0).abs() > 0.001)
            .map(|z| (z.ceil() as i32).max(1))
            .unwrap_or(1);
        let cursor_scale = (output_int_scale * load_mult).max(1);
        let render_cursor = self.cursor_manager.get_render_cursor(cursor_scale);

        // Pre-extract frame widths for adjusted zoom calculation.
        let enlarged_frame_width = if let RenderCursor::Named { cursor: ref c, .. } = &render_cursor
        {
            let (_, f) = c.frame(0);
            Some(f.width)
        } else {
            None
        };
        let normal_frame_width = if load_mult > 1 {
            match self.cursor_manager.get_render_cursor(output_int_scale) {
                RenderCursor::Named { cursor, .. } => {
                    let (_, f) = cursor.frame(0);
                    Some(f.width)
                }
                _ => None,
            }
        } else {
            None
        };

        let output_scale = Scale::from(output.current_scale().fractional_scale());

        let mut push = |elem: PointerRenderElements<R>| {
            if let Some(anim) = &self.pointer_scale_animation {
                let zoom = anim.value();
                if (zoom - 1.0).abs() > 0.001 {
                    let pivot = pointer_pos.to_physical_precise_round(output_scale);
                    match elem {
                        PointerRenderElements::Wayland(e) => {
                            push(PointerRenderElements::RescaledWayland(
                                RescaleRenderElement::from_element(e, pivot, zoom),
                            ));
                            return;
                        }
                        PointerRenderElements::NamedPointer(e) => {
                            // Compute adjusted zoom based on actual loaded image sizes.
                            let adjusted_zoom = match (enlarged_frame_width, normal_frame_width) {
                                (Some(ew), Some(nw)) if nw > 0 => zoom * nw as f64 / ew as f64,
                                _ => zoom / load_mult as f64,
                            }
                            .max(0.0);
                            if (adjusted_zoom - 1.0).abs() > 0.001 && adjusted_zoom > 0.01 {
                                push(PointerRenderElements::RescaledNamedPointer(
                                    RescaleRenderElement::from_element(e, pivot, adjusted_zoom),
                                ));
                            } else {
                                push(PointerRenderElements::NamedPointer(e));
                            }
                            return;
                        }
                        _ => {}
                    }
                }
            }
            push(elem);
        };

        match render_cursor {
            RenderCursor::Hidden => (),
            RenderCursor::Surface { surface, hotspot } => {
                let pointer_pos =
                    (pointer_pos - hotspot.to_f64()).to_physical_precise_round(output_scale);

                push_elements_from_surface_tree(
                    renderer,
                    &surface,
                    pointer_pos,
                    output_scale,
                    1.,
                    Kind::Cursor,
                    &mut |elem| push(elem.into()),
                );
            }
            RenderCursor::Named {
                icon,
                scale,
                cursor,
            } => {
                let (idx, frame) = cursor.frame(self.start_time.elapsed().as_millis() as u32);
                let hotspot = XCursor::hotspot(frame).to_logical(output_int_scale);
                let pointer_pos =
                    (pointer_pos - hotspot.to_f64()).to_physical_precise_round(output_scale);

                // When shake-to-enlarge loads a larger cursor, build the texture
                // directly with output_int_scale to preserve the full pixel data.
                let texture = if load_mult > 1 {
                    MemoryRenderBuffer::from_slice(
                        &frame.pixels_rgba,
                        Fourcc::Argb8888,
                        (frame.width as i32, frame.height as i32),
                        output_int_scale,
                        Transform::Normal,
                        None,
                    )
                } else {
                    self.cursor_texture_cache.get(icon, scale, &cursor, idx)
                };
                match MemoryRenderBufferRenderElement::from_buffer(
                    renderer,
                    pointer_pos,
                    &texture,
                    None,
                    None,
                    None,
                    Kind::Cursor,
                ) {
                    Ok(element) => push(element.into()),
                    Err(err) => {
                        warn!("error importing a cursor texture: {err:?}");
                    }
                }
            }
        }

        if let Some(dnd_icon) = self.dnd_icon.as_ref() {
            let pointer_pos =
                (pointer_pos + dnd_icon.offset.to_f64()).to_physical_precise_round(output_scale);
            push_elements_from_surface_tree(
                renderer,
                &dnd_icon.surface,
                pointer_pos,
                output_scale,
                1.,
                Kind::ScanoutCandidate,
                &mut |elem| push(elem.into()),
            );
        }
    }

    /// Checks if the pointer should be included on a window cast or screenshot.
    ///
    /// Returns `(cursor_global_pos, win_pos)` if the pointer should be included, or `None`
    /// otherwise.
    pub fn pointer_pos_for_window_cast(
        &self,
        mapped: &Mapped,
    ) -> Option<(Point<f64, Logical>, Point<f64, Logical>)> {
        // Tablet cursor.
        if let Some(tablet_pos) = self.tablet_cursor_location {
            let contents = self.contents_under(tablet_pos);
            if let Some((w, HitType::Input { win_pos })) = contents.window {
                if w == mapped.window {
                    // Tablet tools don't currently expose current focus, and don't currently
                    // have grabs. When those are implemented, this branch should be adjusted
                    // to look more similar to the branch below.
                    return Some((tablet_pos, win_pos));
                }
            }
        }
        // Regular cursor.
        else if let Some((w, HitType::Input { win_pos })) = &self.pointer_contents.window {
            if w == &mapped.window {
                // Grabs can modify the pointer focus, making it different from
                // pointer_contents. Notably, gestures like Mod+MMB will remove the pointer
                // focus, and ClickGrab will keep pointer focus on the clicked window even
                // while it's moving over a different window.
                //
                // So, double-check that current_focus() (after grabs) also matches the pointer
                // contents.
                let pointer = self.seat.get_pointer().unwrap();

                // The DnD grab is a bit special because it has its own focus (data device)
                // while the pointer focus is cleared. That focus is not currently exposed from
                // Smithay, and showing DnD icons on window screenshots seems useful, so let's
                // just allow it during DnD grabs.
                let is_dnd_grab = pointer
                    .with_grab(|_, grab| State::is_dnd_grab(grab.as_any()))
                    .unwrap_or(false);

                let current_focus_matches = is_dnd_grab
                    || pointer
                        .current_focus()
                        .map(|focused| self.find_root_shell_surface(&focused))
                        .is_some_and(|focused| mapped.is_wl_surface(&focused));
                if current_focus_matches {
                    // We don't check for pointer visibility because it can only be Visible or
                    // Hidden, and never Disabled (then it wouldn't have focus). Even when the
                    // pointer is Hidden, we want to render it, since the user explicitly
                    // requested show_pointer = true, and otherwise there's no easy way to
                    // screenshot a window with pointer with hide-when-typing because pressing
                    // the screenshot bind will hide the pointer.
                    return Some((pointer.current_location(), *win_pos));
                }
            }
        }

        None
    }

    pub fn refresh_pointer_outputs(&mut self) {
        self.outputs_overlapping_pointer.clear();

        if !self.pointer_visibility.is_visible() {
            return;
        }

        let _span = tracy_client::span!("Niri::refresh_pointer_outputs");

        // Check whether we need to draw the tablet cursor or the regular cursor.
        let pointer_pos = self
            .tablet_cursor_location
            .unwrap_or_else(|| self.seat.get_pointer().unwrap().current_location());

        match self.cursor_manager.cursor_image() {
            CursorImageStatus::Surface(ref surface) => {
                let hotspot = with_states(surface, |states| {
                    states
                        .data_map
                        .get::<CursorImageSurfaceData>()
                        .unwrap()
                        .lock()
                        .unwrap()
                        .hotspot
                })
                .to_f64();

                // FIXME we basically need to pick the largest scale factor across the overlapping
                // outputs, this is how it's usually done in clients as well.
                let mut cursor_scale = 1.;
                let mut cursor_transform = Transform::Normal;
                let mut dnd_scale = 1.;
                let mut dnd_transform = Transform::Normal;
                for output in self.global_space.outputs() {
                    let output_scale = output.current_scale().fractional_scale();
                    let geo = self.global_space.output_geometry(output).unwrap().to_f64();
                    let mut overlaps = false;

                    // Compute pointer surface overlap.

                    // Rounding matching render_pointer().
                    let surface_pos = (pointer_pos - geo.loc - hotspot)
                        .to_physical_precise_round(output_scale)
                        .to_logical(output_scale)
                        + geo.loc;
                    let mut bbox = bbox_from_surface_tree(surface, (0, 0)).to_f64();
                    bbox.loc += surface_pos;

                    if let Some(mut overlap) = geo.intersection(bbox) {
                        overlaps = true;
                        overlap.loc -= surface_pos;
                        cursor_scale = f64::max(cursor_scale, output_scale);
                        // FIXME: using the largest overlapping or "primary" output transform would
                        // make more sense here.
                        cursor_transform = output.current_transform();
                        output_update(output, Some(overlap.to_i32_up()), surface);
                    } else {
                        output_update(output, None, surface);
                    }

                    // Compute DnD icon surface overlap.
                    if let Some(dnd_icon) = &self.dnd_icon {
                        let surface = &dnd_icon.surface;

                        // Rounding matching render_pointer().
                        let surface_pos = (pointer_pos - geo.loc + dnd_icon.offset.to_f64())
                            .to_physical_precise_round(output_scale)
                            .to_logical(output_scale)
                            + geo.loc;
                        let mut bbox = bbox_from_surface_tree(surface, (0, 0)).to_f64();
                        bbox.loc += surface_pos;

                        if let Some(mut overlap) = geo.intersection(bbox) {
                            overlaps = true;
                            overlap.loc -= surface_pos;
                            dnd_scale =
                                f64::max(dnd_scale, output.current_scale().fractional_scale());
                            // FIXME: using the largest overlapping or "primary" output transform
                            // would make more sense here.
                            dnd_transform = output.current_transform();
                            output_update(output, Some(overlap.to_i32_up()), surface);
                        } else {
                            output_update(output, None, surface);
                        }
                    }

                    if overlaps {
                        self.outputs_overlapping_pointer.push(output.clone());
                    }
                }

                with_states(surface, |data| {
                    send_scale_transform(
                        surface,
                        data,
                        output::Scale::Fractional(cursor_scale),
                        cursor_transform,
                    )
                });
                if let Some(dnd_icon) = &self.dnd_icon {
                    let surface = &dnd_icon.surface;
                    with_states(surface, |data| {
                        send_scale_transform(
                            surface,
                            data,
                            output::Scale::Fractional(dnd_scale),
                            dnd_transform,
                        );
                    });
                }
            }
            cursor_image => {
                let icon = if let CursorImageStatus::Named(icon) = cursor_image {
                    *icon
                } else {
                    Default::default()
                };

                let mut dnd_scale = 1.;
                let mut dnd_transform = Transform::Normal;
                for output in self.global_space.outputs() {
                    let mut overlaps = false;
                    let output_scale = output.current_scale().fractional_scale();
                    let geo = self.global_space.output_geometry(output).unwrap().to_f64();

                    // The default cursor is rendered at the right scale for each output, which
                    // means that it may have a different hotspot for each output.
                    let cursor_scale = output.current_scale().integer_scale();
                    let cursor = self
                        .cursor_manager
                        .get_cursor_with_name(icon, cursor_scale)
                        .unwrap_or_else(|| self.cursor_manager.get_default_cursor(cursor_scale));

                    // There's no cursor surface, but there might be a DnD icon.
                    if let Some(dnd_icon) = &self.dnd_icon {
                        let surface = &dnd_icon.surface;

                        // Rounding matching render_pointer().
                        let surface_pos = (pointer_pos - geo.loc + dnd_icon.offset.to_f64())
                            .to_physical_precise_round(output_scale)
                            .to_logical(output_scale)
                            + geo.loc;
                        let mut bbox = bbox_from_surface_tree(surface, (0, 0)).to_f64();
                        bbox.loc += surface_pos;

                        if let Some(mut overlap) = geo.intersection(bbox) {
                            overlaps = true;
                            overlap.loc -= surface_pos;
                            dnd_scale = f64::max(dnd_scale, output_scale);
                            // FIXME: using the largest overlapping or "primary" output transform
                            // would make more sense here.
                            dnd_transform = output.current_transform();
                            output_update(output, Some(overlap.to_i32_up()), surface);
                        } else {
                            output_update(output, None, surface);
                        }
                    }

                    // Check the cursor image itself.
                    if !overlaps {
                        // For simplicity, we always use frame 0 for this computation. Let's hope
                        // the hotspot doesn't change between frames.
                        let frame = &cursor.frames()[0];
                        let hotspot = XCursor::hotspot(frame).to_logical(cursor_scale);

                        // Rounding matching render_pointer().
                        let pos = (pointer_pos - geo.loc - hotspot.to_f64())
                            .to_physical_precise_round(output_scale)
                            .to_logical(output_scale)
                            + geo.loc;
                        let size = Size::new(f64::from(frame.width), f64::from(frame.height))
                            / f64::from(cursor_scale);
                        let bbox = Rectangle::new(pos, size);
                        overlaps = geo.intersection(bbox).is_some();
                    }

                    if overlaps {
                        self.outputs_overlapping_pointer.push(output.clone());
                    }
                }

                if let Some(dnd_icon) = &self.dnd_icon {
                    let surface = &dnd_icon.surface;

                    with_states(surface, |data| {
                        send_scale_transform(
                            surface,
                            data,
                            output::Scale::Fractional(dnd_scale),
                            dnd_transform,
                        );
                    });
                }
            }
        }
    }

    pub fn refresh_layout(&mut self) {
        let layout_is_active = match &self.keyboard_focus {
            KeyboardFocus::Layout { .. } => true,
            KeyboardFocus::LayerShell { .. } => false,

            // Draw layout as active in these cases to reduce unnecessary window animations.
            // There's no confusion because these are both fullscreen modes.
            //
            // FIXME: when going into the screenshot UI from a layer-shell focus, and then back to
            // layer-shell, the layout will briefly draw as active, despite never having focus.
            KeyboardFocus::LockScreen { .. } => true,
            KeyboardFocus::ScreenshotUi => true,
            #[cfg(feature = "xdp-gnome-screencast")]
            KeyboardFocus::ScreenCastPicker => true,
            KeyboardFocus::ExitConfirmDialog => true,
            KeyboardFocus::Overview => true,
            KeyboardFocus::Mru => true,
        };

        self.layout.refresh(layout_is_active);
    }

    pub fn refresh_idle_inhibit(&mut self) {
        let _span = tracy_client::span!("Niri::refresh_idle_inhibit");

        self.idle_inhibiting_surfaces.retain(|s| s.is_alive());

        // The FDO ScreenSaver doesn't currently wake up the event loop when changing its atomic
        // value, so this relies on the frame callback 1 second timer waking up regularly.
        let is_inhibited = self.is_fdo_idle_inhibited.load(Ordering::SeqCst)
            || self.idle_inhibiting_surfaces.iter().any(|surface| {
                with_states(surface, |states| {
                    surface_primary_scanout_output(surface, states).is_some()
                })
            });
        self.idle_notifier_state.set_is_inhibited(is_inhibited);
    }

    pub fn refresh_window_states(&mut self) {
        let _span = tracy_client::span!("Niri::refresh_window_states");

        let config = self.config.borrow();
        self.layout.with_windows_mut(|mapped, _output| {
            mapped.update_tiled_state(config.prefer_no_csd);
        });
        drop(config);
    }

    pub fn refresh_window_rules(&mut self) {
        let _span = tracy_client::span!("Niri::refresh_window_rules");

        let config = self.config.borrow();
        let window_rules = &config.window_rules;

        let mut windows = vec![];
        let mut outputs = HashSet::new();
        self.layout.with_windows_mut(|mapped, output| {
            if mapped.recompute_window_rules_if_needed(window_rules, self.is_at_startup) {
                windows.push(mapped.window.clone());

                if let Some(output) = output {
                    outputs.insert(output.clone());
                }

                // Since refresh_window_rules() is called after refresh_layout(), we need to update
                // the tiled state right here, so that it's picked up by the following
                // send_pending_configure().
                mapped.update_tiled_state(config.prefer_no_csd);
            }
        });
        drop(config);

        for win in windows {
            self.layout.update_window(&win, None);
            win.toplevel()
                .expect("no X11 support")
                .send_pending_configure();
        }
        for output in outputs {
            self.queue_redraw(&output);
        }
    }

    pub fn advance_animations(&mut self) -> bool {
        let _span = tracy_client::span!("Niri::advance_animations");

        self.layout.advance_animations();
        self.config_error_notification.advance_animations();
        self.exit_confirm_dialog.advance_animations();
        self.screenshot_ui.advance_animations();
        #[cfg(feature = "xdp-gnome-screencast")]
        let screen_cast_picker_closed = self.screen_cast_picker.advance_animations();
        #[cfg(not(feature = "xdp-gnome-screencast"))]
        let screen_cast_picker_closed = false;
        self.window_mru_ui.advance_animations();

        for state in self.output_state.values_mut() {
            if let Some(transition) = &mut state.screen_transition {
                if transition.is_done() {
                    state.screen_transition = None;
                }
            }
        }
        screen_cast_picker_closed
    }

    pub fn update_render_elements(&mut self, output: Option<&Output>) {
        self.update_xray_render_elements(output);
        self.layout.update_render_elements(output);

        for (out, state) in self.output_state.iter_mut() {
            if output.is_none_or(|output| out == output) {
                let scale = Scale::from(out.current_scale().fractional_scale());
                let transform = out.current_transform();

                if let Some(transition) = &mut state.screen_transition {
                    transition.update_render_elements(scale, transform);
                }

                let layer_map = layer_map_for_output(out);
                for surface in layer_map.layers() {
                    let Some(mapped) = self.mapped_layer_surfaces.get_mut(surface) else {
                        continue;
                    };
                    let Some(geo) = layer_map.layer_geometry(surface) else {
                        continue;
                    };

                    mapped.update_render_elements(geo.size.to_f64());
                }
            }
        }
    }

    // Updates only those render elements that go in the xray buffer.
    pub fn update_xray_render_elements(&mut self, output: Option<&Output>) {
        for (out, state) in self.output_state.iter_mut() {
            if output.is_none_or(|output| out == output) {
                let scale = Scale::from(out.current_scale().fractional_scale());
                let mode = out.current_mode().unwrap();
                let transform = out.current_transform();
                let size = transform.transform_size(mode.size);

                state.xray.workspaces.clear();
                let mon = self.layout.monitor_for_output(out).unwrap();
                for (ws, geo) in mon.workspaces_with_render_geo() {
                    let bg_color = ws.render_background().color();
                    state.xray.workspaces.push((geo, bg_color));
                }
                state.xray.backdrop_color = state.backdrop_buffer.color();
                let blur_options = BlurOptions::from(self.config.borrow().blur);
                for buf in &state.xray.background {
                    let mut buffer = buf.borrow_mut();
                    buffer.update_size(size, scale);
                    buffer.update_blur_options(blur_options);
                }
                for buf in &state.xray.backdrop {
                    let mut buffer = buf.borrow_mut();
                    buffer.update_size(size, scale);
                    buffer.update_blur_options(blur_options);
                }

                let layer_map = layer_map_for_output(out);
                for surface in layer_map.layers_on(Layer::Background) {
                    let Some(mapped) = self.mapped_layer_surfaces.get_mut(surface) else {
                        continue;
                    };
                    let Some(geo) = layer_map.layer_geometry(surface) else {
                        continue;
                    };

                    mapped.update_render_elements(geo.size.to_f64());
                }
            }
        }
    }

    pub fn update_shaders(&mut self) {
        self.layout.update_shaders();

        for mapped in self.mapped_layer_surfaces.values_mut() {
            mapped.update_shaders();
        }
    }

    pub fn render_to_vec<R: NiriRenderer>(
        &self,
        ctx: RenderCtx<R>,
        output: &Output,
        include_pointer: bool,
    ) -> Vec<OutputRenderElements<R>> {
        let mut elements = Vec::new();
        self.render(ctx, output, include_pointer, &mut |elem| {
            elements.push(elem)
        });

        elements
    }

    #[cfg(feature = "xdp-gnome-screencast")]
    fn refresh_screen_cast_picker_display_previews(
        &self,
        renderer: &mut GlesRenderer,
        host_output: &Output,
    ) {
        if !self.screen_cast_picker.is_host_output(host_output) {
            return;
        }
        if !self.screen_cast_picker.display_previews_due(host_output) {
            return;
        }
        let requests = self
            .screen_cast_picker
            .display_preview_requests(host_output);
        self.screen_cast_picker
            .begin_display_preview_frame(&requests);
        if requests.is_empty() {
            return;
        }

        for request in requests {
            let Some(source) = self
                .global_space
                .outputs()
                .find(|output| output.name() == request.name)
                .cloned()
            else {
                continue;
            };
            let source_size = output_size(&source);
            // Layout elements carry physical locations from their source output.
            let source_scale = Scale::from(source.current_scale().fractional_scale());
            if source_size.w <= 0. || source_size.h <= 0. {
                continue;
            }
            let factor = f64::min(
                request.size.w / source_size.w,
                request.size.h / source_size.h,
            )
            .clamp(0.001, 1.);
            let preview_bounds =
                screen_cast_picker_preview_bounds(source_size, factor, source_scale);
            let ctx = RenderCtx {
                renderer: &mut *renderer,
                target: RenderTarget::Screencast,
                intent: RenderIntent::PickerPreview,
                xray: None,
            };
            let elements = self.render_to_vec(ctx, &source, false);
            let elements: Vec<_> = elements
                .into_iter()
                .map(|element| {
                    RescaleRenderElement::from_element(element, Point::new(0, 0), factor)
                })
                .collect();
            self.screen_cast_picker.update_display_preview(
                &request.name,
                renderer,
                source_scale,
                preview_bounds,
                &elements,
            );
        }
        self.screen_cast_picker.mark_display_previews_refreshed();
    }

    pub fn compute_magnifier_params(&self, output: &Output) -> Option<(f64, Point<i32, Physical>)> {
        if self.magnifier_capture.get() {
            return None;
        }
        let config = self.config.borrow();
        if config.magnifier.off {
            return None;
        }
        let magnifier_anim_ongoing = self
            .magnifier_animation
            .as_ref()
            .map(|a| !a.is_done())
            .unwrap_or(false);
        if !self.magnifier_active && !magnifier_anim_ongoing {
            return None;
        }
        let zoom = if magnifier_anim_ongoing {
            self.magnifier_animation.as_ref().unwrap().value()
        } else {
            self.magnifier_zoom
        };
        if (zoom - 1.0).abs() <= 0.001 {
            return None;
        }
        let pointer_pos = self
            .tablet_cursor_location
            .unwrap_or_else(|| self.seat.get_pointer().unwrap().current_location());
        let output_geo = self.global_space.output_geometry(output).unwrap();

        if config.magnifier.track_cursor {
            if !output_geo.to_f64().contains(pointer_pos) {
                return None;
            }
            let pointer_on_output = pointer_pos - output_geo.loc.to_f64();
            let output_scale = Scale::from(output.current_scale().fractional_scale());
            let pivot = pointer_on_output.to_physical_precise_round(output_scale);
            Some((zoom, pivot))
        } else {
            // Fixed center: capture on first activation, then lock per-output.
            let center = {
                let borrowed = self.magnifier_center.borrow();
                borrowed.as_ref().and_then(|(weak, c)| {
                    if weak.upgrade().as_ref() == Some(output) {
                        Some(*c)
                    } else {
                        None
                    }
                })
            };
            if let Some(c) = center {
                return Some((zoom, self.shown_magnifier_center(output, c)));
            }
            if !output_geo.to_f64().contains(pointer_pos) {
                return None;
            }
            let pointer_on_output = pointer_pos - output_geo.loc.to_f64();
            let output_scale = Scale::from(output.current_scale().fractional_scale());
            let c = pointer_on_output.to_physical_precise_round(output_scale);
            *self.magnifier_center.borrow_mut() = Some((output.downgrade(), c));
            Some((zoom, c))
        }
    }

    pub fn render<R: NiriRenderer>(
        &self,
        mut ctx: RenderCtx<R>,
        output: &Output,
        include_pointer: bool,
        push: &mut dyn FnMut(OutputRenderElements<R>),
    ) {
        let _span = tracy_client::span!("Niri::render");

        let rendering_output = ctx.target == RenderTarget::Output;
        if rendering_output {
            if let Some(preview) = self.config.borrow().debug.preview_render {
                ctx.target = match preview {
                    PreviewRender::Screencast => RenderTarget::Screencast,
                    PreviewRender::ScreenCapture => RenderTarget::ScreenCapture,
                };
            }
        }

        #[cfg(feature = "xdp-gnome-screencast")]
        if rendering_output && self.screen_cast_picker.is_visible() {
            self.refresh_screen_cast_picker_display_previews(
                ctx.renderer.as_gles_renderer(),
                output,
            );
        }

        self.fill_xray_elements(ctx.as_gles(), output);

        // Reborrow to shorten lifetime to be able to put in xray.
        let mut ctx = ctx.r();
        let state = self.output_state.get(output).unwrap();
        ctx.xray = Some(&state.xray);

        if let Some((zoom, pivot)) = self.compute_magnifier_params(output) {
            let scale_cursor = self.config.borrow().magnifier.scale_cursor;
            let mut magnifier_push = |elem| {
                if !scale_cursor {
                    match &elem {
                        OutputRenderElements::Pointer(_) => {
                            push(elem);
                            return;
                        }
                        _ => {}
                    }
                }
                let rescaled = RescaleRenderElement::from_element(Box::new(elem), pivot, zoom);
                push(OutputRenderElements::Magnified(rescaled))
            };
            self.render_inner(
                ctx,
                output,
                include_pointer,
                rendering_output,
                &mut magnifier_push,
            );
        } else {
            self.render_inner(ctx, output, include_pointer, rendering_output, push);
        }

        self.clear_xray_elements(output);
    }

    fn render_inner<R: NiriRenderer>(
        &self,
        mut ctx: RenderCtx<R>,
        output: &Output,
        include_pointer: bool,
        _rendering_output: bool,
        push: &mut dyn FnMut(OutputRenderElements<R>),
    ) {
        let state = self.output_state.get(output).unwrap();
        let output_scale = Scale::from(output.current_scale().fractional_scale());

        let push = if self.debug_draw_opaque_regions {
            &mut move |elem| {
                push_opaque_regions(&elem, output_scale, push);
                push(elem);
            }
        } else {
            push
        };

        // The pointer goes on the top.
        if include_pointer && self.pointer_visibility.is_visible() {
            self.render_pointer(ctx.renderer, output, &mut |elem| push(elem.into()));
        }

        // Next, the screen transition texture.
        {
            if let Some(transition) = &state.screen_transition {
                push(transition.render(ctx.target).into());
            }
        }

        // Next, the exit confirm dialog.
        self.exit_confirm_dialog
            .render(ctx.renderer, output, &mut |elem| push(elem.into()));

        // Next, the config error notification too.
        if let Some(element) = self.config_error_notification.render(ctx.renderer, output) {
            push(element.into());
        }

        // If the session is locked, draw the lock surface.
        if self.is_locked() {
            // Render without xray, which would show the unlocked contents.
            let mut ctx = RenderCtx {
                xray: None,
                ..ctx.r()
            };

            // Include some layer surfaces on the lock screen, e.g. an on-screen keyboard.
            let layer_map = layer_map_for_output(output);
            macro_rules! push_popups_from_layer {
                ($layer:expr) => {{
                    for (mapped, geo) in self.lock_screen_layers(&layer_map, $layer) {
                        let loc = geo.loc.to_f64();
                        mapped.render_popups(ctx.r(), None, loc, XrayPos::default(), &mut |elem| {
                            push(elem.into())
                        });
                    }
                }};
            }
            macro_rules! push_normal_from_layer {
                ($layer:expr) => {{
                    for (mapped, geo) in self.lock_screen_layers(&layer_map, $layer) {
                        let loc = geo.loc.to_f64();
                        mapped.render_normal(ctx.r(), None, loc, XrayPos::default(), &mut |elem| {
                            push(elem.into())
                        });
                    }
                }};
            }
            push_popups_from_layer!(Layer::Overlay);
            push_normal_from_layer!(Layer::Overlay);
            push_popups_from_layer!(Layer::Top);
            push_normal_from_layer!(Layer::Top);
            drop(layer_map);

            if let Some(surface) = state.lock_surface.as_ref() {
                let surface = surface.wl_surface();
                let location = Point::new(0, 0);

                // Render the popups (e.g. an IME popup).
                for (popup, offset) in PopupManager::popups_for_surface(surface) {
                    let surface = popup.wl_surface();
                    let popup_geo = popup.geometry();
                    let surface_loc = location + offset - popup_geo.loc;

                    push_elements_from_surface_tree(
                        ctx.renderer,
                        surface,
                        surface_loc.to_physical_precise_round(output_scale),
                        output_scale,
                        1.,
                        Kind::ScanoutCandidate,
                        &mut |elem| push(elem.into()),
                    );
                }

                push_elements_from_surface_tree(
                    ctx.renderer,
                    surface,
                    location.to_physical_precise_round(output_scale),
                    output_scale,
                    1.,
                    Kind::ScanoutCandidate,
                    &mut |elem| push(elem.into()),
                );
            }

            // Draw the solid color background.
            push(
                SolidColorRenderElement::from_buffer(
                    &state.lock_color_buffer,
                    (0., 0.),
                    1.,
                    Kind::Unspecified,
                )
                .into(),
            );

            return;
        }

        // Prepare the background elements.
        let backdrop = SolidColorRenderElement::from_buffer(
            &state.backdrop_buffer,
            (0., 0.),
            1.,
            Kind::Unspecified,
        )
        .into();

        // Draw the color picker magnifier on top, unless capturing the screen for it.
        if self.pick_color_ui.is_open() && !self.pick_color_capture.get() {
            self.pick_color_ui.render_output(output, &mut |elem| {
                push(OutputRenderElements::Texture(elem))
            });
        }

        // If the screenshot UI is open, draw it.
        if self.screenshot_ui.is_open() {
            if self.compute_magnifier_params(output).is_some() {
                // When the magnifier is active, render all screenshot UI elements
                // to a single texture first. This avoids per-element rounding gaps
                // that RescaleRenderElement::geometry() creates with to_i32_round().
                let size = output.current_mode().unwrap().size;
                let transform = output.current_transform();
                let size = transform.transform_size(size);
                let scale = Scale::from(output.current_scale().fractional_scale());

                let mut ui_elements: Vec<ScreenshotUiRenderElement> = Vec::new();
                self.screenshot_ui
                    .render_output(output, ctx.target, &mut |elem| ui_elements.push(elem));

                let renderer = ctx.renderer.as_gles_renderer();

                let res = render_to_texture(
                    renderer,
                    size,
                    scale,
                    transform,
                    Fourcc::Abgr8888,
                    ui_elements.iter().rev(),
                );

                if let Ok((texture, _sync)) = res {
                    let tex_buffer = TextureBuffer::from_texture(
                        renderer,
                        texture,
                        scale,
                        transform,
                        Vec::new(),
                    );
                    let tex_elem =
                        PrimaryGpuTextureRenderElement(TextureRenderElement::from_texture_buffer(
                            tex_buffer,
                            (0., 0.),
                            1.,
                            None,
                            None,
                            Kind::Unspecified,
                        ));
                    push(OutputRenderElements::Texture(tex_elem));
                }
            } else {
                self.screenshot_ui
                    .render_output(output, ctx.target, &mut |elem| push(elem.into()));
            }

            // Add the backdrop for outputs that were connected while the screenshot UI was open.
            push(backdrop);

            return;
        }

        #[cfg(feature = "xdp-gnome-screencast")]
        if self.screen_cast_picker.is_visible()
            && should_render_screen_cast_picker(_rendering_output, ctx.intent)
        {
            // Render the picker on top of the live output contents, so that the background
            // keeps updating while the picker is open.
            self.screen_cast_picker
                .render(self, output, ctx.r(), &mut |elem| push(elem.into()));
        }

        // Draw the hotkey overlay on top.
        if let Some(element) = self.hotkey_overlay.render(ctx.renderer, output) {
            push(element.into());
        }

        // Then, the Alt-Tab switcher.
        self.window_mru_ui
            .render_output(self, output, ctx.r(), &mut |elem| push(elem.into()));

        // Don't draw the focus ring on the workspaces while interactively moving above those
        // workspaces, since the interactively-moved window already has a focus ring.
        let focus_ring = !self.layout.interactive_move_is_moving_above_output(output);

        // Get monitor elements.
        let mon = self.layout.monitor_for_output(output).unwrap();
        let zoom = mon.overview_zoom();

        // Get layer-shell elements.
        let layer_map = layer_map_for_output(output);

        // We use macros instead of closures to avoid borrowing issues (renderer and push() go
        // into different functions).
        macro_rules! push_popups_from_layer {
            ($layer:expr, $ns:expr, $xray_pos:expr, $backdrop:expr, $push:expr) => {{
                self.render_layer_popups(
                    ctx.r(),
                    $ns,
                    &layer_map,
                    $layer,
                    $xray_pos,
                    $backdrop,
                    $push,
                );
            }};
            ($layer:expr, true) => {{
                push_popups_from_layer!($layer, None, XrayPos::default(), true, &mut |elem| push(
                    elem.into()
                ));
            }};
            ($layer:expr, $ns:expr, $xray_pos:expr, $push:expr) => {{
                push_popups_from_layer!($layer, $ns, $xray_pos, false, $push);
            }};
            ($layer:expr) => {{
                push_popups_from_layer!($layer, None, XrayPos::default(), false, &mut |elem| push(
                    elem.into()
                ));
            }};
        }
        macro_rules! push_normal_from_layer {
            ($layer:expr, $ns:expr, $xray_pos:expr, $backdrop:expr, $push:expr) => {{
                self.render_layer_normal(
                    ctx.r(),
                    $ns,
                    &layer_map,
                    $layer,
                    $xray_pos,
                    $backdrop,
                    $push,
                );
            }};
            ($layer:expr, true) => {{
                push_normal_from_layer!($layer, None, XrayPos::default(), true, &mut |elem| {
                    push(elem.into())
                });
            }};
            ($layer:expr, $ns:expr, $xray_pos:expr, $push:expr) => {{
                push_normal_from_layer!($layer, $ns, $xray_pos, false, $push);
            }};
            ($layer:expr) => {{
                push_normal_from_layer!($layer, None, XrayPos::default(), false, &mut |elem| {
                    push(elem.into())
                });
            }};
        }

        // The overlay layer elements go next.
        push_popups_from_layer!(Layer::Overlay);
        push_normal_from_layer!(Layer::Overlay);

        // When rendering above the top layer, we put the regular monitor elements first.
        // Otherwise, we will render all layer-shell pop-ups and the top layer on top.
        if mon.render_above_top_layer() {
            self.layout
                .render_interactive_move_for_output(ctx.r(), output, &mut |elem| push(elem.into()));

            mon.render_insert_hint_between_workspaces(ctx.renderer, &mut |elem| push(elem.into()));

            mon.render_workspaces(ctx.r(), focus_ring, &mut |elem| push(elem.into()));

            // Draw only the background layer, matching fill_xray_elements(). The idea is that with
            // transparent fullscreen backdrop, the fullscreen window having or not having xray
            // shouldn't change the visuals. This seems to match the visual intent people have when
            // using a transparent fullscreen backdrop.
            push_normal_from_layer!(Layer::Background);

            // We don't expect more than one workspace when render_above_top_layer().
            if let Some((ws, _geo)) = mon.workspaces_with_render_geo().next() {
                push(ws.render_background().into());
            }
        } else {
            push_popups_from_layer!(Layer::Top);
            push_normal_from_layer!(Layer::Top);

            self.layout
                .render_interactive_move_for_output(ctx.r(), output, &mut |elem| push(elem.into()));

            mon.render_insert_hint_between_workspaces(ctx.renderer, &mut |elem| push(elem.into()));

            // Macro instead of closure to avoid borrowing push().
            macro_rules! process {
                ($geo:expr) => {{
                    &mut |elem| {
                        if let Some(elem) = scale_relocate_crop(elem, output_scale, zoom, $geo) {
                            push(elem.into());
                        }
                    }
                }};
            }

            for (ws, geo) in mon.workspaces_with_render_geo() {
                let ns = Some(ws.id().get() as usize);
                let xray_pos = XrayPos::new(geo.loc, zoom);
                push_popups_from_layer!(Layer::Bottom, ns, xray_pos, process!(geo));
                push_popups_from_layer!(Layer::Background, ns, xray_pos, process!(geo));
            }

            mon.render_workspaces(ctx.r(), focus_ring, &mut |elem| push(elem.into()));

            for (ws, geo) in mon.workspaces_with_render_geo() {
                // The render element namespace. This will be set to the workspace index for
                // elements duplicated across workspaces (i.e. background and bottom layers) in
                // order to have their non-xray framebuffer effects separated from each other.
                //
                // This doesn't have to correspond exactly to workspace id or idx, the only
                // requirement is that there's only one framebuffer effect element with a given id +
                // namespace on the frame at once. Id + namespace is used as the cache key in the
                // damage tracker.
                let ns = Some(ws.id().get() as usize);
                let xray_pos = XrayPos::new(geo.loc, zoom);
                push_normal_from_layer!(Layer::Bottom, ns, xray_pos, process!(geo));
                push_normal_from_layer!(Layer::Background, ns, xray_pos, process!(geo));

                process!(geo)(ws.render_background());
            }
        }

        mon.render_workspace_shadows(ctx.renderer, &mut |elem| push(elem.into()));

        // Then the backdrop.
        push_popups_from_layer!(Layer::Background, true);
        push_normal_from_layer!(Layer::Background, true);

        push(backdrop);
    }

    pub fn fill_xray_elements(&self, mut ctx: RenderCtx<GlesRenderer>, output: &Output) {
        let _span = tracy_client::span!("Niri::fill_xray_elements");

        // Make sure the xrayed elements themselves cannot use xray by mistake.
        ctx.xray = None;

        let state = self.output_state.get(output).unwrap();
        let xray = &state.xray;
        let layer_map = layer_map_for_output(output);

        // FIXME: it would be cool to call this code on-demand. It's even relatively simple to do:
        // move this function to after the render_inner() call, check if
        // Rc::strong_count(&xray.background) > 1, and only then construct the elements. This way,
        // only if something referenced the xray buffer will the elements get constructed.
        //
        // Unfortunately, currently this runs into an important limitation: offscreens are rendered
        // immediately deep inside render_inner(), and when they are, they already need the xray
        // elements filled.
        //
        // Perhaps in the future when offscreen rendering becomes on-demand, this optimization will
        // be possible.

        let mut buffer = xray.background[ctx.target as usize].borrow_mut();
        {
            let elements = buffer.elements();
            elements.clear();
            self.render_layer_normal(
                ctx.r(),
                None,
                &layer_map,
                Layer::Background,
                XrayPos::default(),
                false,
                &mut |elem| elements.push(elem.into()),
            );
            // Avoid unused capacity remaining forever.
            elements.shrink_to_fit();
        }

        let mut buffer = xray.backdrop[ctx.target as usize].borrow_mut();
        {
            let elements = buffer.elements();
            elements.clear();
            self.render_layer_normal(
                ctx.r(),
                None,
                &layer_map,
                Layer::Background,
                XrayPos::default(),
                true,
                &mut |elem| elements.push(elem.into()),
            );
            // Avoid unused capacity remaining forever.
            elements.shrink_to_fit();
        }
    }

    pub fn clear_xray_elements(&self, output: &Output) {
        let state = self.output_state.get(output).unwrap();
        let xray = &state.xray;

        // Clear the xray elements for all render targets after all rendering that could use them
        // did so.
        for buf in &xray.background {
            buf.borrow_mut().elements().clear();
        }
        for buf in &xray.backdrop {
            buf.borrow_mut().elements().clear();
        }
    }

    /// Checks if any background layer surface has `block_out_from` set.
    pub fn has_blocked_out_background_layers(&self, output: &Output) -> bool {
        let layer_map = layer_map_for_output(output);
        for for_backdrop in [false, true] {
            for (mapped, _geo) in
                self.layers_in_render_order(&layer_map, Layer::Background, for_backdrop)
            {
                if mapped.rules().block_out_from.is_some() {
                    return true;
                }
            }
        }
        false
    }

    fn layers_in_render_order<'a>(
        &'a self,
        layer_map: &'a LayerMap,
        layer: Layer,
        for_backdrop: bool,
    ) -> impl Iterator<Item = (&'a MappedLayer, Rectangle<i32, Logical>)> {
        // LayerMap returns layers in reverse stacking order.
        layer_map.layers_on(layer).rev().filter_map(move |surface| {
            let mapped = self.mapped_layer_surfaces.get(surface)?;

            if for_backdrop != mapped.place_within_backdrop() {
                return None;
            }

            let geo = layer_map.layer_geometry(surface)?;
            Some((mapped, geo))
        })
    }

    /// Layer surfaces to show when the session is locked.
    ///
    /// Includes layer surfaces of the active input method, so that an on-screen keyboard
    /// can be used on the lock screen.
    fn lock_screen_layers<'a>(
        &'a self,
        layer_map: &'a LayerMap,
        layer: Layer,
    ) -> impl Iterator<Item = (&'a MappedLayer, Rectangle<i32, Logical>)> {
        // FIXME: changes to input_method().client() currently don't queue a redraw because there's
        // no convenient place to do it.
        let client = self.seat.input_method().client();
        self.layers_in_render_order(layer_map, layer, false)
            .filter(move |(mapped, _)| {
                client.is_some() && mapped.surface().wl_surface().client() == client
            })
    }

    fn render_layer_normal<R: NiriRenderer>(
        &self,
        mut ctx: RenderCtx<R>,
        ns: Option<usize>,
        layer_map: &LayerMap,
        layer: Layer,
        xray_pos: XrayPos,
        for_backdrop: bool,
        push: &mut dyn FnMut(LayerSurfaceRenderElement<R>),
    ) {
        for (mapped, geo) in self.layers_in_render_order(layer_map, layer, for_backdrop) {
            let loc = geo.loc.to_f64();
            let xray_pos = xray_pos.offset(loc);
            mapped.render_normal(ctx.r(), ns, loc, xray_pos, push);
        }
    }

    fn render_layer_popups<R: NiriRenderer>(
        &self,
        mut ctx: RenderCtx<R>,
        ns: Option<usize>,
        layer_map: &LayerMap,
        layer: Layer,
        xray_pos: XrayPos,
        for_backdrop: bool,
        push: &mut dyn FnMut(LayerSurfaceRenderElement<R>),
    ) {
        for (mapped, geo) in self.layers_in_render_order(layer_map, layer, for_backdrop) {
            let loc = geo.loc.to_f64();
            let xray_pos = xray_pos.offset(loc);
            mapped.render_popups(ctx.r(), ns, loc, xray_pos, push);
        }
    }

    fn redraw(&mut self, backend: &mut Backend, output: &Output) {
        let _span = tracy_client::span!("Niri::redraw");

        // Verify our invariant.
        let state = self.output_state.get_mut(output).unwrap();
        assert!(matches!(
            state.redraw_state,
            RedrawState::Queued | RedrawState::WaitingForEstimatedVBlankAndQueued(_)
        ));

        let target_presentation_time = state.frame_clock.next_presentation_time();

        // Freeze the clock at the target time.
        self.clock.set_unadjusted(target_presentation_time);

        #[cfg(feature = "xdp-gnome-screencast")]
        let update_all_outputs = self.screen_cast_picker.is_host_output(output)
            && !self
                .screen_cast_picker
                .display_preview_requests(output)
                .is_empty();
        #[cfg(not(feature = "xdp-gnome-screencast"))]
        let update_all_outputs = false;

        // Update render elements unconditionally as they may be used to draw screencasts later.
        if update_all_outputs {
            self.update_render_elements(None);
        } else {
            self.update_render_elements(Some(output));
        }

        let monitors_active = self.monitors_active && backend.is_active();

        let mut res = RenderResult::Skipped;
        if monitors_active {
            // Check if shake-to-enlarge hold duration expired and update animation.
            self.update_pointer_scale_animation(false);
            self.update_magnifier_animation();
            let pointer_anim_ongoing = self
                .pointer_scale_animation
                .as_ref()
                .map(|a| !a.is_done())
                .unwrap_or(false)
                || self
                    .pointer_enlarged_until
                    .map(|t| std::time::Instant::now() < t)
                    .unwrap_or(false);
            let magnifier_anim_ongoing = self
                .magnifier_animation
                .as_ref()
                .map(|a| !a.is_done())
                .unwrap_or(false);
            let magnifier_center_anim_ongoing = self
                .magnifier_center_anim
                .as_ref()
                .is_some_and(|a| a.output.upgrade().as_ref() == Some(output) && !a.is_done());

            let state = self.output_state.get_mut(output).unwrap();
            state.unfinished_animations_remain = self.layout.are_animations_ongoing(Some(output));
            state.unfinished_animations_remain |=
                self.config_error_notification.are_animations_ongoing();
            state.unfinished_animations_remain |= self.exit_confirm_dialog.are_animations_ongoing();
            state.unfinished_animations_remain |= self.screenshot_ui.are_animations_ongoing();
            #[cfg(feature = "xdp-gnome-screencast")]
            {
                state.unfinished_animations_remain |=
                    self.screen_cast_picker.are_animations_ongoing(output);
            }
            state.unfinished_animations_remain |= self.window_mru_ui.are_animations_ongoing();
            state.unfinished_animations_remain |= state.screen_transition.is_some();

            // Also keep redrawing if the current cursor is animated.
            state.unfinished_animations_remain |= self
                .cursor_manager
                .is_current_cursor_animated(output.current_scale().integer_scale());

            state.unfinished_animations_remain |= pointer_anim_ongoing;
            state.unfinished_animations_remain |= magnifier_anim_ongoing;
            state.unfinished_animations_remain |= magnifier_center_anim_ongoing;

            // Also check layer surfaces.
            if !state.unfinished_animations_remain {
                state.unfinished_animations_remain |= layer_map_for_output(output)
                    .layers()
                    .filter_map(|surface| self.mapped_layer_surfaces.get(surface))
                    .any(|mapped| mapped.are_animations_ongoing());
            }

            // Render.
            res = backend.render(self, output, target_presentation_time);
        } else {
            // Keep estimated VBlank timer from queueing unnecessary redraws during animations.
            let state = self.output_state.get_mut(output).unwrap();
            state.unfinished_animations_remain = false;
        }

        // If we didn't submit, queue the estimated timer to fire at the predicted time.
        // It will send frame callbacks if any surfaces wanted them.
        if res != RenderResult::Submitted {
            self.queue_estimated_vblank_timer(output.clone(), target_presentation_time);
        }

        let is_locked = self.is_locked();
        let state = self.output_state.get_mut(output).unwrap();

        if res == RenderResult::Skipped {
            // Update the redraw state on failed render.
            state.redraw_state = if let RedrawState::WaitingForEstimatedVBlank(token)
            | RedrawState::WaitingForEstimatedVBlankAndQueued(token) =
                state.redraw_state
            {
                RedrawState::WaitingForEstimatedVBlank(token)
            } else {
                RedrawState::Idle
            };
        }

        // Update the lock render state on successful render, or if monitors are inactive.
        //
        // When monitors are inactive on a TTY, they have no framebuffer attached,
        // so no sensitive data from a last render will be visible.
        //
        // When the TTY is inactive, we don't know what the framebuffer state is. It might very well
        // remain drawing the old frame, meaning we can't signal the lock yet.
        if res != RenderResult::Skipped || !self.monitors_active {
            state.lock_render_state = if is_locked {
                LockRenderState::Locked
            } else {
                LockRenderState::Unlocked
            };
        }

        // If we're in process of locking the session, check if the requirements were met.
        if state.lock_render_state == LockRenderState::Locked {
            match mem::take(&mut self.lock_state) {
                LockState::Locking(confirmation) => {
                    // Check if all outputs are now locked.
                    let all_locked = self
                        .output_state
                        .values()
                        .all(|state| state.lock_render_state == LockRenderState::Locked);

                    if all_locked {
                        // All outputs are locked, report success.
                        let lock = confirmation.ext_session_lock().clone();
                        confirmation.lock();
                        self.lock_state = LockState::Locked(lock);
                    } else {
                        // Still waiting for other outputs.
                        self.lock_state = LockState::Locking(confirmation);
                    }
                }
                lock_state => self.lock_state = lock_state,
            }
        }

        self.refresh_on_demand_vrr(backend, output);

        // Send the frame callbacks.
        //
        // FIXME: The logic here could be a bit smarter. Currently, during an animation, the
        // surfaces that are visible for the very last frame (e.g. because the camera is moving
        // away) will receive frame callbacks, and the surfaces that are invisible but will become
        // visible next frame will not receive frame callbacks (so they will show stale contents for
        // one frame). We could advance the animations for the next frame and send frame callbacks
        // according to the expected new positions.
        //
        // However, this should probably be restricted to sending frame callbacks to more surfaces,
        // to err on the safe side.
        self.send_frame_callbacks(output, monitors_active);
        backend.with_primary_renderer(|renderer| {
            #[cfg(feature = "xdp-gnome-screencast")]
            {
                // Render and send to PipeWire screencast streams.
                self.render_for_screen_cast(renderer, output, target_presentation_time);

                // FIXME: when a window is hidden, it should probably still receive frame callbacks
                // and get rendered for screen cast. This is currently
                // unimplemented, but happens to work by chance, since output
                // redrawing is more eager than it should be.
                self.render_windows_for_screen_cast(renderer, output, target_presentation_time);
            }

            self.render_for_screencopy_with_damage(renderer, output);
            self.render_for_image_copy_capture(renderer, output, target_presentation_time);
            self.render_windows_for_image_copy_capture(renderer, output, target_presentation_time);
            self.render_for_image_copy_cursor_capture(renderer, output, target_presentation_time);
        });
    }

    fn queue_estimated_vblank_timer(&mut self, output: Output, target_presentation_time: Duration) {
        let output_state = self.output_state.get_mut(&output).unwrap();
        match mem::take(&mut output_state.redraw_state) {
            RedrawState::Idle => unreachable!(),
            RedrawState::Queued => (),
            RedrawState::WaitingForVBlank { .. } => unreachable!(),
            RedrawState::WaitingForEstimatedVBlank(token)
            | RedrawState::WaitingForEstimatedVBlankAndQueued(token) => {
                output_state.redraw_state = RedrawState::WaitingForEstimatedVBlank(token);
                return;
            }
        }

        let now = get_monotonic_time();
        let mut duration = target_presentation_time.saturating_sub(now);

        // No use setting a zero timer, since we'll send frame callbacks anyway right after the call
        // to render(). This can happen for example with unknown presentation time from DRM.
        if duration.is_zero() {
            duration += output_state
                .frame_clock
                .refresh_interval()
                // Unknown refresh interval, i.e. winit backend. Would be good to estimate it
                // somehow but it's not that important for this code path.
                .unwrap_or(Duration::from_micros(16_667));
        }

        trace!("queueing estimated vblank timer to fire in {duration:?}");

        let timer = Timer::from_duration(duration);
        let token = self
            .event_loop
            .insert_source(timer, move |_, _, data| {
                data.niri
                    .on_estimated_vblank_timer(&data.backend, output.clone());
                TimeoutAction::Drop
            })
            .unwrap();
        output_state.redraw_state = RedrawState::WaitingForEstimatedVBlank(token);
    }

    fn on_estimated_vblank_timer(&mut self, backend: &Backend, output: Output) {
        let span = tracy_client::span!("Niri::on_estimated_vblank_timer");

        let name = output.name();
        span.emit_text(&name);

        let Some(output_state) = self.output_state.get_mut(&output) else {
            error!("missing output state for {name}");
            return;
        };

        // We waited for the timer, now we can send frame callbacks again.
        output_state.frame_callback_sequence = output_state.frame_callback_sequence.wrapping_add(1);

        match mem::replace(&mut output_state.redraw_state, RedrawState::Idle) {
            RedrawState::WaitingForEstimatedVBlank(_) => (),
            // The timer fired just in front of a redraw.
            RedrawState::WaitingForEstimatedVBlankAndQueued(_) => {
                output_state.redraw_state = RedrawState::Queued;
                return;
            }
            // Unexpected states, but let's not crash the compositor.
            // https://github.com/niri-wm/niri/issues/4781
            state @ (RedrawState::Idle
            | RedrawState::Queued
            | RedrawState::WaitingForVBlank { .. }) => {
                error!(
                    "unexpected redraw state for output {name} \
                    (should be WaitingForEstimatedVBlank or WaitingForEstimatedVBlankAndQueued): \
                    {state:?}"
                );
            }
        }

        if output_state.unfinished_animations_remain {
            self.queue_redraw(&output);
        } else {
            let monitors_active = self.monitors_active && backend.is_active();
            self.send_frame_callbacks(&output, monitors_active);
        }
    }

    pub fn refresh_on_demand_vrr(&mut self, backend: &mut Backend, output: &Output) {
        let _span = tracy_client::span!("Niri::refresh_on_demand_vrr");

        let name = output.user_data().get::<OutputName>().unwrap();
        let on_demand = self
            .config
            .borrow()
            .outputs
            .find(name)
            .is_some_and(|output| output.is_vrr_on_demand());
        if !on_demand {
            return;
        }

        // Check for fullscreen-only VRR first as that's cheaper.
        let mon = self.layout.monitor_for_output(output).unwrap();
        // We allow the overlay layer and floating windows for this check
        // so VRR keeps working with overlays.
        let current = mon
            .fullscreen_window_above_top_layer()
            .is_some_and(|mapped| {
                mapped.rules().variable_refresh_rate == Some(VrrRule::FullscreenOnly)
            });

        let current = current
            || self.layout.windows_for_output(output).any(|mapped| {
                mapped.rules().variable_refresh_rate == Some(VrrRule::On) && {
                    let mut visible = false;
                    mapped.window.with_surfaces(|surface, states| {
                        if visible {
                            // Skip checking.
                            return;
                        }

                        if surface_primary_scanout_output(surface, states).as_ref() == Some(output)
                        {
                            visible = true;
                        }
                    });
                    visible
                }
            });

        backend.set_output_on_demand_vrr(self, output, current);
    }

    pub fn output_allows_tearing(&self, output: &Output) -> bool {
        self.layout.windows_for_output(output).any(|mapped| {
            let mut visible = false;
            let mut hint = false;
            let mut content_type = ContentType::None;

            mapped.window.with_surfaces(|surface, states| {
                if surface_primary_scanout_output(surface, states).as_ref() != Some(output) {
                    return;
                }

                visible = true;

                let mut state = states
                    .cached_state
                    .get::<TearingControlSurfaceCachedState>();
                hint |= *state.current().presentation_hint() == PresentationHint::Async;
                drop(state);

                let declared = *states
                    .cached_state
                    .get::<ContentTypeSurfaceCachedState>()
                    .current()
                    .content_type();
                // Keep the most specific declaration: any surface that says game or video is what
                // we are after, so prefer those over None/Photo.
                if content_type == ContentType::None {
                    content_type = declared;
                }
            });

            let rules = mapped.rules();
            let allowed = tearing_allowed(
                rules.allow_tearing,
                rules.allow_tearing_content_type.as_deref(),
                hint,
                content_type,
            );

            if tracing::enabled!(tracing::Level::TRACE) {
                use crate::utils::with_toplevel_role;
                let app_id = with_toplevel_role(mapped.toplevel(), |role| role.app_id.clone());
                // `none` is the protocol's "nothing declared" default, not a content category, so
                // spell it out in the log instead of printing a bare `None`.
                let declared = match content_type {
                    ContentType::None => "none (client declared no content type)",
                    ContentType::Game => "game",
                    ContentType::Video => "video",
                    ContentType::Photo => "photo",
                    _ => "unknown",
                };
                tracing::trace!(
                    window = mapped.id().get(),
                    ?app_id,
                    visible,
                    rule = ?rules.allow_tearing,
                    content_types = ?rules.allow_tearing_content_type,
                    declared_content_type = declared,
                    client_hint = hint,
                    allowed,
                    "tearing decision"
                );
            }

            allowed && visible
        })
    }

    /// Content type a window declared, and whether its rules allow tearing.
    ///
    /// The result ignores whether the window is currently visible on the output, which is the extra
    /// condition [`Self::output_allows_tearing`] applies.
    pub fn window_tearing_info(&self, mapped: &Mapped) -> (Option<niri_ipc::ContentType>, bool) {
        let mut hint = false;
        let mut content_type = ContentType::None;

        mapped.window.with_surfaces(|_surface, states| {
            let mut state = states
                .cached_state
                .get::<TearingControlSurfaceCachedState>();
            hint |= *state.current().presentation_hint() == PresentationHint::Async;
            drop(state);

            let declared = *states
                .cached_state
                .get::<ContentTypeSurfaceCachedState>()
                .current()
                .content_type();
            if content_type == ContentType::None {
                content_type = declared;
            }
        });

        let rules = mapped.rules();
        let allowed = tearing_allowed(
            rules.allow_tearing,
            rules.allow_tearing_content_type.as_deref(),
            hint,
            content_type,
        );

        (ipc_content_type(content_type), allowed)
    }

    pub fn update_primary_scanout_output(
        &self,
        output: &Output,
        render_element_states: &RenderElementStates,
    ) {
        // FIXME: potentially tweak the compare function. The default one currently always prefers a
        // higher refresh-rate output, which is not always desirable (i.e. with a very small
        // overlap).
        //
        // While we only have cursors and DnD icons crossing output boundaries though, it doesn't
        // matter all that much.
        if let CursorImageStatus::Surface(surface) = &self.cursor_manager.cursor_image() {
            with_surface_tree_downward(
                surface,
                (),
                |_, _, _| TraversalAction::DoChildren(()),
                |surface, states, _| {
                    update_surface_primary_scanout_output(
                        surface,
                        output,
                        states,
                        None,
                        render_element_states,
                        default_primary_scanout_output_compare,
                    );
                },
                |_, _, _| true,
            );
        }

        if let Some(surface) = self.dnd_icon.as_ref().map(|icon| &icon.surface) {
            with_surface_tree_downward(
                surface,
                (),
                |_, _, _| TraversalAction::DoChildren(()),
                |surface, states, _| {
                    update_surface_primary_scanout_output(
                        surface,
                        output,
                        states,
                        None,
                        render_element_states,
                        default_primary_scanout_output_compare,
                    );
                },
                |_, _, _| true,
            );
        }

        // We're only updating the current output's windows and layer surfaces. This should be fine
        // as in niri they can only be rendered on a single output at a time.
        //
        // The reason to do this at all is that it keeps track of whether the surface is visible or
        // not in a unified way with the pointer surfaces, which makes the logic elsewhere simpler.

        for mapped in self.layout.windows_for_output(output) {
            let win = &mapped.window;
            let offscreen_data = mapped.offscreen_data();
            let offscreen_data = offscreen_data.as_ref();

            win.with_surfaces(|surface, states| {
                let primary_scanout_output = states
                    .data_map
                    .get_or_insert_threadsafe(Mutex::<PrimaryScanoutOutput>::default);
                let mut primary_scanout_output = primary_scanout_output.lock().unwrap();

                let mut id = Id::from_wayland_resource(surface);

                if let Some(data) = offscreen_data {
                    // We have offscreen data; it's likely that all surfaces are on it.
                    if data.states.element_was_presented(id.clone()) {
                        // If the surface was presented to the offscreen, use the offscreen's id.
                        id = data.id.clone();
                    }

                    // If we the surface wasn't presented to the offscreen it can mean:
                    //
                    // - The surface was invisible. For example, it's obscured by another surface on
                    //   the offscreen, or simply isn't mapped.
                    // - The surface is rendered separately from the offscreen, for example: popups
                    //   during the window resize animation.
                    //
                    // In both of these cases, using the original surface element id and the
                    // original states is the correct thing to do. We may find the surface in the
                    // original states (in the second case). Either way, we definitely know it is
                    // *not* in the offscreen, and we won't miss it.
                    //
                    // There's one edge case: if the surface is both in the offscreen and separate,
                    // and the offscreen itself is invisible, while the separate surface is
                    // visible. In this case we'll currently mark the surface as invisible. We
                    // don't really use offscreens like that however, and if we start, it's easy
                    // enough to fix (need an extra check).
                }

                primary_scanout_output.update_from_render_element_states(
                    id,
                    output,
                    None,
                    render_element_states,
                    |_, _, output, _| output,
                );
            });
        }

        let xray = &self.output_state[output].xray;
        let xray_bg = xray.background[RenderTarget::Output as usize].borrow();
        let xray_bd = xray.backdrop[RenderTarget::Output as usize].borrow();

        for layer in layer_map_for_output(output).layers() {
            let surface = layer.wl_surface();
            let is_background = layer.layer() == Layer::Background;

            with_surfaces_surface_tree(surface, |surface, states| {
                let primary_scanout_output = states
                    .data_map
                    .get_or_insert_threadsafe(Mutex::<PrimaryScanoutOutput>::default);
                let mut primary_scanout_output = primary_scanout_output.lock().unwrap();
                let mut id = Id::from_wayland_resource(surface);

                // Background layers may be invisible normally but visible through an xray
                // background effect. Try to find it and use the xray element's id in this case.
                //
                // FIXME: this won't work if there's another layer of offscreen (e.g. window with
                // an xray background during its opening animation). But hopefully with the
                // refactor to draw background effects outside offscreens it won't be a problem.
                if is_background && !render_element_states.element_was_presented(id.clone()) {
                    // A layer may be present either in background or backdrop, never in both.
                    if xray_bg
                        .render_element_states()
                        .is_some_and(|s| s.element_was_presented(id.clone()))
                    {
                        id = xray_bg.id().clone();
                    } else if xray_bd
                        .render_element_states()
                        .is_some_and(|s| s.element_was_presented(id.clone()))
                    {
                        id = xray_bd.id().clone();
                    }
                }

                primary_scanout_output.update_from_render_element_states(
                    id,
                    output,
                    None,
                    render_element_states,
                    // Layer surfaces are shown only on one output at a time.
                    |_, _, output, _| output,
                );
            });

            // Popups never go into xray buffers.
            for (popup, _) in PopupManager::popups_for_surface(surface) {
                let surface = popup.wl_surface();
                with_surfaces_surface_tree(surface, |surface, states| {
                    update_surface_primary_scanout_output(
                        surface,
                        output,
                        states,
                        None,
                        render_element_states,
                        // Layer surfaces are shown only on one output at a time.
                        |_, _, output, _| output,
                    );
                });
            }
        }

        if let Some(surface) = &self.output_state[output].lock_surface {
            let surface = surface.wl_surface();

            with_surface_tree_downward(
                surface,
                (),
                |_, _, _| TraversalAction::DoChildren(()),
                |surface, states, _| {
                    update_surface_primary_scanout_output(
                        surface,
                        output,
                        states,
                        None,
                        render_element_states,
                        default_primary_scanout_output_compare,
                    );
                },
                |_, _, _| true,
            );

            for (popup, _) in PopupManager::popups_for_surface(surface) {
                let surface = popup.wl_surface();
                with_surfaces_surface_tree(surface, |surface, states| {
                    update_surface_primary_scanout_output(
                        surface,
                        output,
                        states,
                        None,
                        render_element_states,
                        // Lock surfaces are shown only on one output at a time.
                        |_, _, output, _| output,
                    );
                });
            }
        }
    }

    pub fn add_syncobj_state(&mut self, device_fd: smithay::backend::drm::DrmDeviceFd) {
        let disable_syncobj = env::var_os("NIRI_DISABLE_SYNCOBJ").is_some();
        if !supports_syncobj_eventfd(&device_fd) || disable_syncobj {
            self.remove_syncobj_state();
            return;
        }

        if let Some(state) = self.syncobj_state.as_mut() {
            state.update_device(device_fd);
        } else {
            self.syncobj_state = Some(DrmSyncobjState::new::<State>(
                &self.display_handle,
                device_fd,
            ))
        }
        debug!("explicit sync enabled for primary gpu")
    }

    pub fn remove_syncobj_state(&mut self) {
        let Some(state) = self.syncobj_state.take() else {
            return;
        };

        let global = state.into_global();
        self.display_handle.disable_global::<State>(global.clone());
        self.event_loop
            .insert_source(
                Timer::from_duration(Duration::from_secs(10)),
                move |_, _, state| {
                    state
                        .niri
                        .display_handle
                        .remove_global::<State>(global.clone());
                    TimeoutAction::Drop
                },
            )
            .unwrap();
    }

    pub fn send_dmabuf_feedbacks(
        &self,
        output: &Output,
        feedback: &SurfaceDmabufFeedback,
        render_element_states: &RenderElementStates,
    ) {
        let _span = tracy_client::span!("Niri::send_dmabuf_feedbacks");

        // We can unconditionally send the current output's feedback to regular and layer-shell
        // surfaces, as they can only be displayed on a single output at a time. Even if a surface
        // is currently invisible, this is the DMABUF feedback that it should know about.
        for mapped in self.layout.windows_for_output(output) {
            mapped.window.send_dmabuf_feedback(
                output,
                |_, _| Some(output.clone()),
                |surface, _| {
                    select_dmabuf_feedback(
                        surface,
                        render_element_states,
                        &feedback.render,
                        &feedback.scanout,
                        &feedback.r#async,
                    )
                },
            );
        }

        for surface in layer_map_for_output(output).layers() {
            surface.send_dmabuf_feedback(
                output,
                |_, _| Some(output.clone()),
                |surface, _| {
                    select_dmabuf_feedback(
                        surface,
                        render_element_states,
                        &feedback.render,
                        &feedback.scanout,
                        &feedback.r#async,
                    )
                },
            );
        }

        if let Some(surface) = &self.output_state[output].lock_surface {
            let surface = surface.wl_surface();

            send_dmabuf_feedback_surface_tree(
                surface,
                output,
                |_, _| Some(output.clone()),
                |surface, _| {
                    select_dmabuf_feedback(
                        surface,
                        render_element_states,
                        &feedback.render,
                        &feedback.scanout,
                        &feedback.r#async,
                    )
                },
            );

            for (popup, _) in PopupManager::popups_for_surface(surface) {
                let surface = popup.wl_surface();
                send_dmabuf_feedback_surface_tree(
                    surface,
                    output,
                    |_, _| Some(output.clone()),
                    |surface, _| {
                        select_dmabuf_feedback(
                            surface,
                            render_element_states,
                            &feedback.render,
                            &feedback.scanout,
                            &feedback.r#async,
                        )
                    },
                );
            }
        }

        if let Some(surface) = self.dnd_icon.as_ref().map(|icon| &icon.surface) {
            send_dmabuf_feedback_surface_tree(
                surface,
                output,
                surface_primary_scanout_output,
                |surface, _| {
                    select_dmabuf_feedback(
                        surface,
                        render_element_states,
                        &feedback.render,
                        &feedback.scanout,
                        &feedback.r#async,
                    )
                },
            );
        }

        if let CursorImageStatus::Surface(surface) = &self.cursor_manager.cursor_image() {
            send_dmabuf_feedback_surface_tree(
                surface,
                output,
                surface_primary_scanout_output,
                |surface, _| {
                    select_dmabuf_feedback(
                        surface,
                        render_element_states,
                        &feedback.render,
                        &feedback.scanout,
                        &feedback.r#async,
                    )
                },
            );
        }
    }

    pub fn send_frame_callbacks(&mut self, output: &Output, monitors_active: bool) {
        let _span = tracy_client::span!("Niri::send_frame_callbacks");

        let mindbg = std::env::var_os("NIRI_MINDBG").is_some();
        let state = self.output_state.get(output).unwrap();
        let sequence = state.frame_callback_sequence;

        #[cfg(feature = "xdp-gnome-screencast")]
        let picker_display_preview = self.screen_cast_picker.is_display_previewing_host(output);
        #[cfg(feature = "xdp-gnome-screencast")]
        let picker_window_previews: HashSet<_> = self
            .screen_cast_picker
            .host_window_preview_ids(output)
            .into_iter()
            .collect();

        // HACK: we set this to true for mapped windows that are screencast targets to keep them
        // redrawing even when they are invisible.
        //
        // This is a workaround until we do it properly (famous last words).
        //
        // The reason it works is that currently niri will attempt to redraw an output whenever any
        // window on this output commits, without checking if the window is currently visible. In
        // particular, windows on other workspaces will still queue output redraws, even though they
        // are guaranteed to be invisible. The rendering will then notice that nothing changed, and
        // won't actually touch the GPU, but it will still queue an estimated vblank and send frame
        // callbacks, letting this code keep sending frame callbacks to invisible windows.
        //
        // When niri stops queueing redraws in response to guaranteed-invisible windows, this
        // workaround will stop working, so we'll need to do it properly then (by keeping the frame
        // callback timer going through some other means).
        let ignore_primary_output = Cell::new(false);

        let should_send = |surface: &WlSurface, states: &SurfaceData| {
            // Do the standard primary scanout output check. For pointer surfaces it deduplicates
            // the frame callbacks across potentially multiple outputs, and for regular windows and
            // layer-shell surfaces it avoids sending frame callbacks to invisible surfaces.
            if !ignore_primary_output.get() {
                let current_primary_output = surface_primary_scanout_output(surface, states);
                if current_primary_output.as_ref() != Some(output) {
                    return None;
                }
            }

            // Next, check the throttling status.
            let frame_throttling_state = states
                .data_map
                .get_or_insert(SurfaceFrameThrottlingState::default);
            let mut last_sent_at = frame_throttling_state.last_sent_at.borrow_mut();

            let mut send = true;

            // If we already sent a frame callback to this surface this output refresh
            // cycle, don't send one again to prevent empty-damage commit busy loops.
            if let Some((last_output, last_sequence)) = &*last_sent_at {
                if last_output == output && *last_sequence == sequence {
                    send = false;
                }
            }

            if send {
                *last_sent_at = Some((output.clone(), sequence));
                Some(output.clone())
            } else {
                None
            }
        };

        let frame_callback_time = get_monotonic_time();

        // While the grid overview is open, minimized windows show live previews in it, so they
        // need frame callbacks despite not being part of any output's scanout.
        let minimized_grid_previews = self.layout.is_grid_overview_open_on(output);

        for mapped in self.layout.windows_for_output_mut(output) {
            #[cfg(feature = "xdp-gnome-screencast")]
            if picker_display_preview || picker_window_previews.contains(&mapped.id().get()) {
                // Surfaces visible behind the picker keep their regular frame callbacks, while
                // ones visible only in previews are throttled to the preview interval.
                mapped.send_frame(
                    output,
                    frame_callback_time,
                    Some(PREVIEW_FRAME_INTERVAL),
                    should_send,
                );
                continue;
            }
            // Fast-track callbacks also flow to minimized windows that haven't been suspended
            // yet: their client may still be responding to the minimize configure (e.g. the
            // default-size resize when expelling out of a multi-window column), and
            // callback-paced clients like Chromium won't commit it on idle throttling alone.
            // The commit suspends them (suspend_minimized_hidden), dropping them back to the
            // regular throttling.
            if mapped.is_minimized() && (minimized_grid_previews || !mapped.is_suspended()) {
                if mindbg {
                    debug!(
                        target: "niri::mindbg",
                        "frame->min id={:?} out={} suspended={} grid_preview={} size={:?}",
                        mapped.id(),
                        output.name(),
                        mapped.is_suspended(),
                        minimized_grid_previews,
                        mapped.window.geometry().size,
                    );
                }
                mapped.send_frame(
                    output,
                    frame_callback_time,
                    Some(PREVIEW_FRAME_INTERVAL),
                    |_, _| None,
                );
                continue;
            }

            if mapped.is_window_cast_target() {
                ignore_primary_output.set(true);
            } else if !monitors_active {
                // Don't normally send frame callbacks to windows when monitors are powered off.
                continue;
            }

            mapped.send_frame(output, frame_callback_time, None, should_send);

            ignore_primary_output.set(false);
        }

        // Everything else is never force-redrawn.
        if !monitors_active {
            return;
        }

        for surface in layer_map_for_output(output).layers() {
            #[cfg(feature = "xdp-gnome-screencast")]
            if picker_display_preview {
                surface.send_frame(
                    output,
                    frame_callback_time,
                    Some(PREVIEW_FRAME_INTERVAL),
                    should_send,
                );
                continue;
            }
            surface.send_frame(output, frame_callback_time, None, should_send);
        }

        if let Some(surface) = &self.output_state[output].lock_surface {
            let surface = surface.wl_surface();

            send_frames_surface_tree(surface, output, frame_callback_time, None, should_send);

            for (popup, _) in PopupManager::popups_for_surface(surface) {
                let surface = popup.wl_surface();
                send_frames_surface_tree(surface, output, frame_callback_time, None, should_send);
            }
        }

        if let Some(surface) = self.dnd_icon.as_ref().map(|icon| &icon.surface) {
            send_frames_surface_tree(surface, output, frame_callback_time, None, should_send);
        }

        if let CursorImageStatus::Surface(surface) = self.cursor_manager.cursor_image() {
            send_frames_surface_tree(surface, output, frame_callback_time, None, should_send);
        }
    }

    pub fn send_throttle_frame_callbacks(&mut self) -> f64 {
        let _span = tracy_client::span!("Niri::send_throttle_frame_callbacks");

        // Make up a bogus output; we don't care about it here anyway, just the throttling timer.
        let output = LazyCell::new(|| {
            Output::new(
                String::new(),
                PhysicalProperties {
                    size: Size::from((0, 0)),
                    subpixel: Subpixel::Unknown,
                    make: String::new(),
                    model: String::new(),
                    serial_number: String::new(),
                },
            )
        });

        let frame_callback_time = get_monotonic_time();

        // Find the highest throttle FPS requested by any throttled window.
        //
        // This does mean that an unlucky combination of values can result in one of the windows
        // getting throttled up to 2× slower, but that's not a big deal.
        let mut throttle_fps = 0.;

        self.layout.with_windows_mut(|mapped, _| {
            // Don't check if the window is actually invisible for simplicity, also so that the
            // window doesn't drop to 1 FPS every time it's made visible and then invisible again,
            // due to waiting for the slowed-down throttle timer.
            let fps = mapped.rules().offscreen_fps;
            if fps > 0. {
                throttle_fps = f64::max(throttle_fps, fps);

                let secs = 1. / f64::max(fps, 0.001);
                // Subtract 1 ms to reduce the chance of timer aliasing.
                let secs = secs - 0.001;
                mapped.send_frame(
                    &output,
                    frame_callback_time,
                    Some(Duration::from_secs_f64(secs)),
                    |_, _| None,
                );
            }
        });

        throttle_fps
    }

    pub fn force_send_frame_callbacks(&mut self) {
        let _span = tracy_client::span!("Niri::force_send_frame_callbacks");

        // Make up a bogus output; we don't care about it here anyway, just the throttling timer.
        let output = Output::new(
            String::new(),
            PhysicalProperties {
                size: Size::from((0, 0)),
                subpixel: Subpixel::Unknown,
                make: String::new(),
                model: String::new(),
                serial_number: String::new(),
            },
        );

        let frame_callback_time = get_monotonic_time();

        self.layout.with_windows_mut(|mapped, _| {
            mapped.send_frame(
                &output,
                frame_callback_time,
                Some(Duration::ZERO),
                |_, _| None,
            );
        });
    }

    pub fn take_presentation_feedbacks(
        &mut self,
        output: &Output,
        render_element_states: &RenderElementStates,
    ) -> OutputPresentationFeedback {
        let mut feedback = OutputPresentationFeedback::new(output);

        if let CursorImageStatus::Surface(surface) = &self.cursor_manager.cursor_image() {
            take_presentation_feedback_surface_tree(
                surface,
                &mut feedback,
                surface_primary_scanout_output,
                |surface, _| {
                    surface_presentation_feedback_flags_from_states(
                        surface,
                        None,
                        render_element_states,
                    )
                },
            );
        }

        if let Some(surface) = self.dnd_icon.as_ref().map(|icon| &icon.surface) {
            take_presentation_feedback_surface_tree(
                surface,
                &mut feedback,
                surface_primary_scanout_output,
                |surface, _| {
                    surface_presentation_feedback_flags_from_states(
                        surface,
                        None,
                        render_element_states,
                    )
                },
            );
        }

        for mapped in self.layout.windows_for_output(output) {
            mapped.window.take_presentation_feedback(
                &mut feedback,
                surface_primary_scanout_output,
                |surface, _| {
                    surface_presentation_feedback_flags_from_states(
                        surface,
                        None,
                        render_element_states,
                    )
                },
            )
        }

        for surface in layer_map_for_output(output).layers() {
            surface.take_presentation_feedback(
                &mut feedback,
                surface_primary_scanout_output,
                |surface, _| {
                    surface_presentation_feedback_flags_from_states(
                        surface,
                        None,
                        render_element_states,
                    )
                },
            );
        }

        if let Some(surface) = &self.output_state[output].lock_surface {
            let surface = surface.wl_surface();

            take_presentation_feedback_surface_tree(
                surface,
                &mut feedback,
                surface_primary_scanout_output,
                |surface, _| {
                    surface_presentation_feedback_flags_from_states(
                        surface,
                        None,
                        render_element_states,
                    )
                },
            );

            for (popup, _) in PopupManager::popups_for_surface(surface) {
                let surface = popup.wl_surface();

                take_presentation_feedback_surface_tree(
                    surface,
                    &mut feedback,
                    surface_primary_scanout_output,
                    |surface, _| {
                        surface_presentation_feedback_flags_from_states(
                            surface,
                            None,
                            render_element_states,
                        )
                    },
                );
            }
        }

        feedback
    }

    pub fn render_for_screencopy_with_damage(
        &mut self,
        renderer: &mut GlesRenderer,
        output: &Output,
    ) {
        let _span = tracy_client::span!("Niri::render_for_screencopy_with_damage");

        let mut screencopy_state = mem::take(&mut self.screencopy_state);

        screencopy_state.with_queues_mut(|queue| {
            let (damage_tracker, screencopy) = queue.split();
            if let Some(screencopy) = screencopy {
                if screencopy.output() == output {
                    let ctx = RenderCtx {
                        renderer,
                        target: RenderTarget::ScreenCapture,
                        intent: RenderIntent::Normal,
                        xray: None,
                    };
                    let offset = screencopy.region_loc().upscale(-1);
                    let mut elements = Vec::new();
                    self.render(ctx, output, screencopy.overlay_cursor(), &mut |elem| {
                        let elem =
                            RelocateRenderElement::from_element(elem, offset, Relocate::Relative);
                        elements.push(elem);
                    });

                    let (damages, states) = Self::damage_screencopy_internal(
                        output,
                        &elements,
                        damage_tracker,
                        screencopy,
                    );
                    if let Some(damages) = damages {
                        // Convert from Physical coordinates back to Buffer coordinates.
                        let transform = output.current_transform();
                        let physical_size = transform.transform_size(screencopy.buffer_size());
                        let damages = damages.iter().map(|dmg| {
                            dmg.to_logical(1).to_buffer(
                                1,
                                transform.invert(),
                                &physical_size.to_logical(1),
                            )
                        });

                        screencopy.damage(damages);

                        let reference_luminance =
                            self.output_capture_reference_luminance(screencopy.output());
                        let render_result = Self::render_for_screencopy_internal(
                            renderer,
                            damage_tracker,
                            &elements,
                            states,
                            screencopy,
                            reference_luminance,
                        );
                        match render_result {
                            Ok(sync) => {
                                queue.pop().submit_after_sync(false, sync, &self.event_loop);
                            }
                            Err(err) => {
                                // Recreate damage tracker to report full damage next check.
                                *damage_tracker =
                                    OutputDamageTracker::new((0, 0), 1.0, Transform::Normal);
                                queue.pop();
                                warn!("error rendering for screencopy: {err:?}");
                            }
                        }
                    } else {
                        trace!("no damage found, waiting till next redraw");
                    }
                };
            }
        });

        self.screencopy_state = screencopy_state;
    }

    pub fn render_for_screencopy_without_damage(
        &mut self,
        renderer: &mut GlesRenderer,
        manager: &ZwlrScreencopyManagerV1,
        screencopy: Screencopy,
    ) -> anyhow::Result<()> {
        let _span = tracy_client::span!("Niri::render_for_screencopy");

        let output = screencopy.output();
        ensure!(
            self.output_state.contains_key(output),
            "screencopy output missing"
        );

        self.update_render_elements(Some(output));

        let ctx = RenderCtx {
            renderer,
            target: RenderTarget::ScreenCapture,
            intent: RenderIntent::Normal,
            xray: None,
        };
        let offset = screencopy.region_loc().upscale(-1);
        let mut elements = Vec::new();
        self.render(ctx, output, screencopy.overlay_cursor(), &mut |elem| {
            let elem = RelocateRenderElement::from_element(elem, offset, Relocate::Relative);
            elements.push(elem);
        });

        let reference_luminance = self.output_capture_reference_luminance(output);
        let Some(damage_tracker) = self.screencopy_state.damage_tracker(manager) else {
            error!("screencopy queue must not be deleted as long as frames exist");
            bail!("screencopy queue missing");
        };

        let (_damages, states) =
            Self::damage_screencopy_internal(output, &elements, damage_tracker, &screencopy);
        let res = Self::render_for_screencopy_internal(
            renderer,
            damage_tracker,
            &elements,
            states,
            &screencopy,
            reference_luminance,
        );
        let res = res.map(|sync| screencopy.submit_after_sync(false, sync, &self.event_loop));

        if res.is_err() {
            // Recreate damage tracker to report full damage next check.
            *damage_tracker = OutputDamageTracker::new((0, 0), 1.0, Transform::Normal);
        }

        res
    }

    /// Renders the elements into the frame's buffer and completes the frame.
    ///
    /// Returns `true` if it succeeded and `false` otherwise.
    fn capture_image_copy_frame(
        &self,
        renderer: &mut GlesRenderer,
        s: &mut ImageCopySession,
        damage: Vec<Rectangle<i32, BufferCoords>>,
        transform: Transform,
        buffer_size: Size<i32, BufferCoords>,
        elements: &[impl RenderElement<GlesRenderer>],
        states: RenderElementStates,
        target_presentation_time: Duration,
    ) -> bool {
        let frame = s.pending_frame.take().unwrap();
        let buffer = frame.buffer();
        let Some(capture_buffer) = image_copy_capture_impl::capture_buffer(&buffer, buffer_size)
        else {
            frame.fail(CaptureFailureReason::BufferConstraints);
            return false;
        };

        let res = capture_buffer.render(
            renderer,
            &mut s.damage_tracker,
            elements,
            states,
            DEFAULT_REFERENCE_LUMINANCE,
        );
        match res {
            Ok(sync) => {
                image_copy_capture_impl::frame_success_after_sync(
                    frame,
                    transform,
                    damage,
                    target_presentation_time,
                    sync,
                    &self.event_loop,
                );
                true
            }
            Err(err) => {
                warn!("error rendering for image copy capture: {err:?}");
                frame.fail(CaptureFailureReason::Unknown);
                false
            }
        }
    }

    pub fn render_for_image_copy_capture(
        &mut self,
        renderer: &mut GlesRenderer,
        output: &Output,
        target_presentation_time: Duration,
    ) {
        let Some(mode) = output.current_mode() else {
            return;
        };

        let _span = tracy_client::span!("Niri::render_for_image_copy_capture");

        let size = mode.size;
        let scale: Scale<f64> = output.current_scale().fractional_scale().into();
        let transform = output.current_transform();

        // Sessions with a single output only differ by whether they capture the
        // cursor, so at most two renders are needed regardless of how many
        // clients are capturing.
        let mut cached_elements: [Option<Vec<_>>; 2] = [None, None];

        let mut sessions = mem::take(&mut self.image_copy_sessions);
        for s in &mut sessions {
            // Cheapest check first.
            if s.pending_frame.is_none() {
                continue;
            }

            let Some(s_output) = image_copy_capture_impl::source_output(&s.session.source()) else {
                continue;
            };
            if s_output != *output {
                continue;
            }

            // Recreate the damage tracker if the output changed.
            reset_damage_tracker_if_changed(&mut s.damage_tracker, size, scale, transform);

            let draw_cursor = s.session.draw_cursor();
            let cached = &mut cached_elements[usize::from(draw_cursor)];
            let elements = cached.get_or_insert_with(|| {
                let ctx = RenderCtx {
                    renderer: &mut *renderer,
                    target: RenderTarget::ScreenCapture,
                    intent: RenderIntent::Normal,
                    xray: None,
                };
                let mut elements = Vec::new();
                self.render(ctx, output, draw_cursor, &mut |elem| {
                    elements.push(elem);
                });
                elements
            });

            let (damage, states) = s.damage_tracker.damage_output(1, elements).unwrap();
            let Some(damage) = damage else {
                // No damage, capture the frame later.
                continue;
            };

            // Convert from Physical coordinates back to Buffer coordinates.
            let physical_size = transform.transform_size(size);
            let damage: Vec<Rectangle<i32, BufferCoords>> = damage
                .iter()
                .map(|dmg| {
                    dmg.to_logical(1)
                        .to_buffer(1, transform.invert(), &physical_size.to_logical(1))
                })
                .collect();

            let buffer_size = Size::<i32, BufferCoords>::from((size.w, size.h));
            if !self.capture_image_copy_frame(
                renderer,
                s,
                damage,
                transform,
                buffer_size,
                elements,
                states,
                target_presentation_time,
            ) {
                // Report full damage next time.
                s.damage_tracker = OutputDamageTracker::new(size, scale, transform);
            }
        }

        if !self.image_copy_sessions.is_empty() {
            error!("session added while rendering image-copy-capture frame");
            sessions.append(&mut self.image_copy_sessions);
        }
        self.image_copy_sessions = sessions;
    }

    pub fn render_windows_for_image_copy_capture(
        &mut self,
        renderer: &mut GlesRenderer,
        output: &Output,
        target_presentation_time: Duration,
    ) {
        let _span = tracy_client::span!("Niri::render_windows_for_image_copy_capture");

        let scale: Scale<f64> = output.current_scale().fractional_scale().into();

        let mut sessions = mem::take(&mut self.image_copy_sessions);
        for s in &mut sessions {
            if s.pending_frame.is_none() {
                continue;
            }

            let source = s.session.source();
            let Some(id) = image_copy_capture_impl::source_mapped_id(&source) else {
                continue;
            };
            let Some((mapped, Some(win_output))) = self.find_mapped_output_by_id(id) else {
                continue;
            };
            if *win_output != *output {
                continue;
            }

            let bbox = mapped.capture_bbox(scale);
            let size = bbox.size;
            let buffer_size = Size::<_, BufferCoords>::from((size.w, size.h));

            // Recreate the damage tracker if the buffer size or output scale changed.
            reset_damage_tracker_if_changed(&mut s.damage_tracker, size, scale, Transform::Normal);

            let mut elements = Vec::new();
            if s.session.draw_cursor() && self.pointer_visibility.is_visible() {
                // We ignore pointer_pos, but we're drawing in output coordinates, so it's fine.
                if let Some((_, win_pos)) = self.pointer_pos_for_window_cast(mapped) {
                    let buf_pos = win_pos + bbox.loc.to_f64().to_logical(scale);
                    let pos = buf_pos.to_physical_precise_round(scale).upscale(-1);
                    self.render_pointer(renderer, output, &mut |elem| {
                        elements.push(WindowCaptureRenderElement::Pointer(
                            RelocateRenderElement::from_element(elem, pos, Relocate::Relative),
                        ));
                    });
                }
            }

            let ctx = RenderCtx {
                renderer,
                // Consistent with outputs and wlr-screencopy.
                target: RenderTarget::ScreenCapture,
                intent: RenderIntent::Normal,
                xray: None,
            };
            mapped.render_for_screen_cast(ctx, scale, &mut |elem| {
                elements.push(WindowCaptureRenderElement::Window(elem));
            });

            let (damage, states) = s.damage_tracker.damage_output(1, &elements).unwrap();
            let Some(damage) = damage else {
                // No damage, capture the frame later.
                continue;
            };

            let damage: Vec<Rectangle<i32, BufferCoords>> = damage
                .iter()
                .map(|dmg| {
                    Rectangle::new(
                        (dmg.loc.x, dmg.loc.y).into(),
                        (dmg.size.w, dmg.size.h).into(),
                    )
                })
                .collect();

            if !self.capture_image_copy_frame(
                renderer,
                s,
                damage,
                Transform::Normal,
                buffer_size,
                &elements,
                states,
                target_presentation_time,
            ) {
                // Report full damage next time.
                s.damage_tracker = OutputDamageTracker::new(size, scale, Transform::Normal);
            }
        }

        // This shouldn't be possible since sessions are only added from the
        // ImageCopyCaptureHandler callbacks, which run in dispatch_clients()
        // (i.e., not in here), but append just in case it ever changes...
        if !self.image_copy_sessions.is_empty() {
            error!("session added while rendering image-copy-capture frame");
            sessions.append(&mut self.image_copy_sessions);
        }
        self.image_copy_sessions = sessions;
    }

    pub fn render_for_image_copy_cursor_capture(
        &mut self,
        renderer: &mut GlesRenderer,
        output: &Output,
        target_presentation_time: Duration,
    ) {
        let _span = tracy_client::span!("Niri::render_for_image_copy_cursor_capture");

        let scale: Scale<f64> = output.current_scale().fractional_scale().into();

        // The cursor render is the same for all sessions on the output.
        let mut cached_cursor = None;

        let mut sessions = mem::take(&mut self.image_copy_cursor_sessions);
        for s in &mut sessions {
            if s.pending_frame.is_none() {
                continue;
            }

            let Some(s_output) =
                image_copy_capture_impl::source_session_output(self, &s.session.source())
            else {
                continue;
            };
            if s_output != *output {
                continue;
            }

            let (elements, geometry) = cached_cursor
                .get_or_insert_with(|| self.render_cursor_for_capture(renderer, output));

            let size_changed = s
                .session
                .current_constraints()
                .is_none_or(|c| (c.size.w, c.size.h) != (geometry.size.w, geometry.size.h));
            if size_changed {
                // Cannot capture a frame for outdated constraints, so fail it
                // before sending the new constraints (otherwise clients which
                // re-negotiate on failure may miss the new `done`).
                if let Some(frame) = s.pending_frame.take() {
                    frame.fail(CaptureFailureReason::BufferConstraints);
                }
                let constraints =
                    image_copy_capture_impl::cursor_capture_constraints(geometry.size);
                s.session.update_constraints(constraints);
                continue;
            }
            // Buffer -> Physical
            let size = Size::<i32, Physical>::new(geometry.size.w, geometry.size.h);

            // Recreate the damage tracker if the cursor buffer size or output scale changed.
            reset_damage_tracker_if_changed(&mut s.damage_tracker, size, scale, Transform::Normal);

            let (damage, states) = s.damage_tracker.damage_output(1, elements).unwrap();
            if damage.is_none() {
                // No change, capture the frame later.
                //
                // FIXME: also check if the cursor hotspot changed (which could happen without
                // damage) and redraw the cursor in this case too. This needs exposing
                // CursorSessionRef::hotspot() from Smithay.
                continue;
            }

            let frame = s.pending_frame.take().unwrap();
            let buffer = frame.buffer();
            let capture_buffer = image_copy_capture_impl::capture_buffer(&buffer, geometry.size);
            if !matches!(capture_buffer, Some(CaptureBuffer::Shm(_))) {
                frame.fail(CaptureFailureReason::BufferConstraints);
                // Report full damage next time.
                s.damage_tracker = OutputDamageTracker::new(size, scale, Transform::Normal);
                continue;
            }

            let res = render_to_shm(
                renderer,
                &mut s.damage_tracker,
                &buffer,
                elements,
                states,
                self.output_capture_reference_luminance(output),
            );
            match res {
                Ok(()) => {
                    s.session
                        .set_cursor_hotspot((geometry.hotspot.x, geometry.hotspot.y));

                    let full_damage = vec![Rectangle::from_size(geometry.size)];
                    frame.success(Transform::Normal, full_damage, target_presentation_time);
                }
                Err(err) => {
                    warn!("error rendering for cursor capture: {err:?}");
                    frame.fail(CaptureFailureReason::Unknown);
                    // Report full damage next time.
                    s.damage_tracker = OutputDamageTracker::new(size, scale, Transform::Normal);
                }
            }
        }

        // This shouldn't be possible since sessions are only added from the
        // ImageCopyCaptureHandler callbacks, which run in dispatch_clients()
        // (i.e., not in here), but append just in case it ever changes...
        if !self.image_copy_cursor_sessions.is_empty() {
            error!("session added while rendering image-copy-capture frame");
            sessions.append(&mut self.image_copy_cursor_sessions);
        }
        self.image_copy_cursor_sessions = sessions;
    }

    pub fn render_cursor_for_capture(
        &self,
        renderer: &mut GlesRenderer,
        output: &Output,
    ) -> (
        Vec<RelocateRenderElement<PointerRenderElements<GlesRenderer>>>,
        CursorCaptureGeometry,
    ) {
        let output_scale = output.current_scale();
        let scale = Scale::from(output_scale.fractional_scale());

        let mut elements = Vec::new();
        self.render_pointer(renderer, output, &mut |elem| elements.push(elem));

        // We need the elements at (0, 0) for damage tracking.
        let geo = encompassing_geo(scale, elements.iter());
        let off = geo.loc.upscale(-1);

        let elements = elements
            .into_iter()
            .map(|elem| RelocateRenderElement::from_element(elem, off, Relocate::Relative))
            .collect();

        let output_loc = self.global_space.output_geometry(output).unwrap().loc;
        let pointer_loc = self
            .tablet_cursor_location
            .unwrap_or_else(|| self.seat.get_pointer().unwrap().current_location());
        let hotspot =
            (pointer_loc - output_loc.to_f64()).to_physical_precise_round(scale) - geo.loc;

        // Physical -> Buffer
        let mut size = Size::new(geo.size.w, geo.size.h);
        let hotspot = Point::new(hotspot.x, hotspot.y);

        // Fall back to the nominal cursor size when the cursor is currently hidden or has no
        // buffer, so that the session always has valid constraints.
        if size.is_empty() {
            let int_scale = output_scale.integer_scale();
            let fallback = i32::from(self.config.borrow().cursor.xcursor_size) * int_scale;
            size = Size::from((fallback, fallback));
        }

        let geometry = CursorCaptureGeometry { size, hotspot };
        (elements, geometry)
    }

    /// Sends cursor position, hotspot and size to cursor sessions independently
    /// of the cursor image.
    pub fn refresh_image_copy_cursor_sessions(&mut self) {
        if self.image_copy_cursor_sessions.is_empty() {
            return;
        }

        let _span = tracy_client::span!("Niri::refresh_image_copy_cursor_sessions");

        let pointer_pos = self
            .tablet_cursor_location
            .unwrap_or_else(|| self.seat.get_pointer().unwrap().current_location());

        let mut sessions = mem::take(&mut self.image_copy_cursor_sessions);
        for s in &mut sessions {
            let source = s.session.source();

            let (mapped, output) =
                if let Some(id) = image_copy_capture_impl::source_mapped_id(&source) {
                    let Some((mapped, Some(output))) = self.find_mapped_output_by_id(id) else {
                        s.session.set_cursor_pos(None);
                        continue;
                    };
                    (Some(mapped), output.clone())
                } else {
                    let Some(output) = image_copy_capture_impl::source_output(&source) else {
                        s.session.set_cursor_pos(None);
                        continue;
                    };
                    (None, output)
                };

            let Some(output_geo) = self.global_space.output_geometry(&output) else {
                s.session.set_cursor_pos(None);
                continue;
            };

            let scale = Scale::from(output.current_scale().fractional_scale());

            let pos = if !self.pointer_visibility.is_visible() {
                None
            } else if let Some(mapped) = mapped {
                // For window casts, we intentionally use the same logic as in PipeWire: the window
                // must have pointer focus to show the pointer. The reasoning is to prevent
                // accidental leaking of pointer position when not interacting with the window.
                //
                // While this may seem to contradict the protocol wording, I'd argue one of the
                // readings does allow it.
                //
                // > The cursor enters the captured area when the cursor image
                // > intersects with the captured area.
                //
                // For windows, the captured area is the window itself, not a cut-out of the output.
                // Therefore, we consider the pointer to not intersect the "captured area" when the
                // window doesn't have pointer focus. (Otherwise the pointer would need to be
                // displayed even when it's over a different window completely covering the casted
                // one.)
                self.pointer_pos_for_window_cast(mapped)
                    .map(|(pointer_pos, win_pos)| {
                        let bbox = mapped.capture_bbox(scale);
                        let buf_pos = win_pos + bbox.loc.to_f64().to_logical(scale);
                        let ipos = (pointer_pos - output_geo.loc.to_f64() - buf_pos)
                            .to_physical_precise_round(scale);
                        Point::from((ipos.x, ipos.y))
                    })
            } else {
                // Cursors are considered to have entered if any part of the image
                // intersects the output, not just the hotspot, so the position may
                // be negative or past the edge.
                //
                // The imagecopy protocol specifies this interpretation
                // specifically, even though it differs from wl_pointer.enter,
                // including the coordinates being outside the output bounds. This
                // is also how wlroots implements it.
                //
                // This intentionally differs from how PipeWire casts work since PW
                // requires the pointer to be within the output bounds, but this
                // isn't relevant (or wanted) for the imagecopy protocol.
                self.outputs_overlapping_pointer.contains(&output).then(|| {
                    // Unlike frame damage, the position is in transformed buffer coordinates,
                    // i.e. the displayed orientation, so the output transform is not undone here.
                    // This matches wlroots.
                    let pos: Point<i32, Physical> =
                        (pointer_pos - output_geo.loc.to_f64()).to_physical_precise_round(scale);

                    Point::from((pos.x, pos.y))
                })
            };
            s.session.set_cursor_pos(pos);
        }
        // This shouldn't be possible since sessions are only added from the
        // ImageCopyCaptureHandler callbacks, which run in dispatch_clients()
        // (i.e., not in here), but append just in case it ever changes...
        if !self.image_copy_cursor_sessions.is_empty() {
            error!("session added while rendering image-copy-capture frame");
            sessions.append(&mut self.image_copy_cursor_sessions);
        }
        self.image_copy_cursor_sessions = sessions;
    }

    fn damage_screencopy_internal<'a>(
        output: &Output,
        elements: &[impl Element],
        damage_tracker: &'a mut OutputDamageTracker,
        screencopy: &Screencopy,
    ) -> (
        Option<&'a Vec<Rectangle<i32, Physical>>>,
        RenderElementStates,
    ) {
        let size = screencopy.buffer_size();
        let scale: Scale<f64> = output.current_scale().fractional_scale().into();
        let transform = output.current_transform();

        reset_damage_tracker_if_changed(damage_tracker, size, scale, transform);

        // Just checked damage tracker has static mode
        damage_tracker.damage_output(1, elements).unwrap()
    }

    #[allow(clippy::type_complexity)]
    fn render_for_screencopy_internal(
        renderer: &mut GlesRenderer,
        damage_tracker: &mut OutputDamageTracker,
        elements: &[impl RenderElement<GlesRenderer>],
        states: RenderElementStates,
        screencopy: &Screencopy,
        reference_luminance: f64,
    ) -> anyhow::Result<SyncPoint> {
        let buffer = screencopy.buffer();
        let sync = match buffer {
            CaptureBuffer::Dma(_) => buffer
                .render(
                    renderer,
                    damage_tracker,
                    elements,
                    states,
                    reference_luminance,
                )
                .context("error rendering to screencopy dmabuf")?,
            CaptureBuffer::Shm(_) => {
                let _ = buffer
                    .render(
                        renderer,
                        damage_tracker,
                        elements,
                        states,
                        reference_luminance,
                    )
                    .context("error rendering to screencopy shm buffer")?;
                SyncPoint::signaled()
            }
        };
        Ok(sync)
    }

    pub fn refresh_mapped_cast_window_rules(&mut self) {
        // O(N^2) but should be fine since there aren't many casts usually.
        self.layout.with_windows_mut(|mapped, _| {
            let id = mapped.id();

            let mut value = false;
            // Same as for IPC, one-shot screenshots aren't casts.
            for session in self.image_copy_sessions.iter().filter(|s| s.is_cast()) {
                let source = session.session.source();
                if image_copy_capture_impl::source_mapped_id(&source) == Some(id) {
                    value = true;
                    break;
                }
            }

            #[cfg(feature = "xdp-gnome-screencast")]
            if !value {
                let id = CastTarget::Window { id: id.get() };
                // Find regardless of cast.is_active.
                value = self.casting.casts.iter().any(|cast| cast.target == id);
            }

            mapped.set_is_window_cast_target(value);
        });
    }

    #[cfg(not(feature = "xdp-gnome-screencast"))]
    pub fn stop_casts_for_target(&mut self, _target: CastTarget) {}

    #[cfg(not(feature = "xdp-gnome-screencast"))]
    pub fn stop_cast(&mut self, _session_id: crate::utils::CastSessionId) {}

    pub fn debug_toggle_damage(&mut self) {
        self.debug_draw_damage = !self.debug_draw_damage;

        if self.debug_draw_damage {
            for (output, state) in &mut self.output_state {
                state.debug_damage_tracker = OutputDamageTracker::from_output(output);
            }
        }

        self.queue_redraw_all();
    }

    /// Renders a square region of the output, without the color picker magnifier, and downloads
    /// its RGBA8 pixels.
    pub fn capture_pick_color_region(
        &self,
        renderer: &mut GlesRenderer,
        output: &Output,
        origin: Point<i32, Physical>,
        side: i32,
    ) -> Option<Vec<u8>> {
        use smithay::backend::renderer::ExportMem as _;

        let _span = tracy_client::span!("Niri::capture_pick_color_region");

        let scale = Scale::from(output.current_scale().fractional_scale());
        let ctx = RenderCtx {
            renderer,
            // This is an interactive operation so we can render without blocking out.
            target: RenderTarget::Output,
            intent: RenderIntent::Normal,
            xray: None,
        };
        let was_capture = self.pick_color_capture.replace(true);
        let elements = self.render_to_vec(ctx, output, false);
        self.pick_color_capture.set(was_capture);

        let mapping = render_and_download(
            renderer,
            Size::from((side, side)),
            scale,
            Transform::Normal,
            Fourcc::Abgr8888,
            elements.iter().rev().map(|elem| {
                RelocateRenderElement::from_element(elem, origin.upscale(-1), Relocate::Relative)
            }),
        )
        .map_err(|err| warn!("error capturing screen for color picking: {err:?}"))
        .ok()?;
        let pixels = renderer
            .map_texture(&mapping)
            .map_err(|err| warn!("error mapping color picker capture: {err:?}"))
            .ok()?;
        Some(pixels.to_vec())
    }

    pub fn capture_screenshots<'a>(
        &'a self,
        renderer: &'a mut GlesRenderer,
    ) -> impl Iterator<Item = (Output, [OutputScreenshot; 3])> + 'a {
        self.global_space.outputs().cloned().filter_map(|output| {
            let size = output.current_mode().unwrap().size;
            let transform = output.current_transform();
            let size = transform.transform_size(size);

            let scale = Scale::from(output.current_scale().fractional_scale());
            let targets = [
                RenderTarget::Output,
                RenderTarget::Screencast,
                RenderTarget::ScreenCapture,
            ];
            let screenshot = targets.map(|target| {
                let ctx = RenderCtx {
                    renderer,
                    target,
                    intent: RenderIntent::Normal,
                    xray: None,
                };
                let was_magnifier_capture = self.magnifier_capture.replace(true);
                let elements = self.render_to_vec(ctx, &output, false);
                let elements = elements.iter().rev();

                let res = render_to_texture(
                    renderer,
                    size,
                    scale,
                    Transform::Normal,
                    Fourcc::Abgr8888,
                    elements,
                );
                if let Err(err) = &res {
                    warn!("error rendering output {}: {err:?}", output.name());
                }
                let res_output = res.ok();

                let mut pointer = Vec::new();

                // We check the pointer visibility for Disabled (and not .is_visible()) in order to
                // show the pointer even when it's hidden through cursor {} options. The user can
                // then toggle it in the screenshot UI as needed.
                if self.pointer_visibility != PointerVisibility::Disabled {
                    self.render_pointer(renderer, &output, &mut |elem| pointer.push(elem));
                }

                self.magnifier_capture.set(was_magnifier_capture);

                let res_pointer = if pointer.is_empty() {
                    None
                } else {
                    let res = render_to_encompassing_texture(
                        renderer,
                        scale,
                        Transform::Normal,
                        Fourcc::Abgr8888,
                        &pointer,
                    );
                    if let Err(err) = &res {
                        warn!("error rendering pointer for {}: {err:?}", output.name());
                    }
                    res.ok()
                };

                res_output.map(|(texture, _)| {
                    OutputScreenshot::from_textures(
                        renderer,
                        scale,
                        texture,
                        res_pointer.map(|(texture, _, geo)| (texture, geo)),
                    )
                })
            });

            if screenshot.iter().any(|res| res.is_none()) {
                return None;
            }

            let screenshot = screenshot.map(|res| res.unwrap());
            Some((output, screenshot))
        })
    }

    pub fn screenshot(
        &mut self,
        renderer: &mut GlesRenderer,
        output: &Output,
        write_to_disk: bool,
        include_pointer: bool,
        path: Option<String>,
    ) -> anyhow::Result<()> {
        self.screenshot_with_reply(renderer, output, write_to_disk, include_pointer, path, None)
    }

    pub fn screenshot_with_reply(
        &mut self,
        renderer: &mut GlesRenderer,
        output: &Output,
        write_to_disk: bool,
        include_pointer: bool,
        path: Option<String>,
        ipc_reply: Option<ScreenshotReplySender>,
    ) -> anyhow::Result<()> {
        self.screenshot_with_replies(
            renderer,
            output,
            write_to_disk,
            include_pointer,
            path,
            ipc_reply,
            None,
        )
    }

    pub fn screenshot_with_replies(
        &mut self,
        renderer: &mut GlesRenderer,
        output: &Output,
        write_to_disk: bool,
        include_pointer: bool,
        path: Option<String>,
        ipc_reply: Option<ScreenshotReplySender>,
        path_reply: Option<ScreenshotPathReplySender>,
    ) -> anyhow::Result<()> {
        let _span = tracy_client::span!("Niri::screenshot");

        self.update_render_elements(Some(output));

        let size = output.current_mode().unwrap().size;
        let transform = output.current_transform();
        let size = transform.transform_size(size);

        let scale = Scale::from(output.current_scale().fractional_scale());
        set_sdr_capture_blend(renderer, self.output_capture_reference_luminance(output));
        let ctx = RenderCtx {
            renderer,
            target: RenderTarget::ScreenCapture,
            intent: RenderIntent::Normal,
            xray: None,
        };
        let elements = self.render_to_vec(ctx, output, include_pointer);
        let elements = elements.iter().rev();
        let pixels = render_to_vec(
            renderer,
            size,
            scale,
            Transform::Normal,
            Fourcc::Abgr8888,
            elements,
        )?;

        self.save_screenshot_with_replies(size, pixels, write_to_disk, path, ipc_reply, path_reply)
            .context("error saving screenshot")
    }

    pub fn screenshot_window(
        &self,
        renderer: &mut GlesRenderer,
        output: &Output,
        mapped: &Mapped,
        write_to_disk: bool,
        show_pointer: bool,
        path: Option<String>,
    ) -> anyhow::Result<()> {
        self.screenshot_window_with_reply(
            renderer,
            output,
            mapped,
            write_to_disk,
            show_pointer,
            path,
            None,
        )
    }

    pub fn screenshot_window_with_reply(
        &self,
        renderer: &mut GlesRenderer,
        output: &Output,
        mapped: &Mapped,
        write_to_disk: bool,
        show_pointer: bool,
        path: Option<String>,
        ipc_reply: Option<ScreenshotReplySender>,
    ) -> anyhow::Result<()> {
        self.screenshot_window_with_replies(
            renderer,
            output,
            mapped,
            write_to_disk,
            show_pointer,
            path,
            ipc_reply,
            None,
        )
    }

    pub fn screenshot_window_with_replies(
        &self,
        renderer: &mut GlesRenderer,
        output: &Output,
        mapped: &Mapped,
        write_to_disk: bool,
        show_pointer: bool,
        path: Option<String>,
        ipc_reply: Option<ScreenshotReplySender>,
        path_reply: Option<ScreenshotPathReplySender>,
    ) -> anyhow::Result<()> {
        let target = RenderTarget::ScreenCapture;
        if target.should_hide(mapped.rules().block_out_from) {
            // We won't have any elements to render. Saving a fully transparent picture is odd.
            bail!("window is hidden from screen capture");
        }

        let _span = tracy_client::span!("Niri::screenshot_window");

        let was_magnifier_capture = self.magnifier_capture.replace(true);

        let scale = Scale::from(output.current_scale().fractional_scale());
        let alpha =
            if mapped.sizing_mode().is_fullscreen() || mapped.is_ignoring_opacity_window_rule() {
                1.
            } else {
                mapped.rules().opacity.unwrap_or(1.).clamp(0., 1.)
            };

        let mut elements: Vec<WindowScreenshotRenderElement<GlesRenderer>> = Vec::new();

        // Add pointer if requested and it's over this window.
        if show_pointer {
            if let Some((_, win_pos)) = self.pointer_pos_for_window_cast(mapped) {
                // Pointer elements are at output-local physical coords.
                // Relocate by -win_pos to make them window-relative.
                let pos = win_pos.to_physical_precise_round(scale).upscale(-1);
                self.render_pointer(renderer, output, &mut |elem| {
                    let elem = RelocateRenderElement::from_element(elem, pos, Relocate::Relative);
                    elements.push(elem.into());
                });
            }
        }
        let pointer_count = elements.len();

        set_sdr_capture_blend(renderer, self.output_capture_reference_luminance(output));
        let ctx = RenderCtx {
            renderer,
            target,
            intent: RenderIntent::Normal,
            xray: None,
        };
        mapped.render(
            ctx,
            mapped.window.geometry().loc.to_f64(),
            scale,
            alpha,
            XrayPos::default(),
            &mut |elem| elements.push(elem.into()),
        );

        // The pointer is not included in encompassing_geo because we don't want it to expand the
        // screenshot size.
        let geo = encompassing_geo(scale, elements.iter().skip(pointer_count));
        let elements = elements.iter().rev().map(|elem| {
            RelocateRenderElement::from_element(elem, geo.loc.upscale(-1), Relocate::Relative)
        });
        let pixels = render_to_vec(
            renderer,
            geo.size,
            scale,
            Transform::Normal,
            Fourcc::Abgr8888,
            elements,
        )?;

        self.magnifier_capture.set(was_magnifier_capture);

        self.save_screenshot_with_replies(
            geo.size,
            pixels,
            write_to_disk,
            path,
            ipc_reply,
            path_reply,
        )
        .context("error saving screenshot")
    }

    #[cfg(feature = "dbus")]
    pub fn screenshot_area_with_reply(
        &mut self,
        renderer: &mut GlesRenderer,
        output: &Output,
        area: Rectangle<i32, Logical>,
        path_reply: ScreenshotPathReplySender,
    ) -> anyhow::Result<()> {
        let _span = tracy_client::span!("Niri::screenshot_area");

        ensure!(
            area.size.w > 0 && area.size.h > 0,
            "screenshot area is empty"
        );
        self.update_render_elements(Some(output));

        let output_size = output
            .current_mode()
            .context("output has no current mode")?
            .size;
        let output_size = output.current_transform().transform_size(output_size);
        let scale_value = output.current_scale().fractional_scale();
        let scale = Scale::from(scale_value);
        let physical_area = area.to_f64().to_physical_precise_round(scale_value);

        ensure!(
            physical_area.loc.x >= 0
                && physical_area.loc.y >= 0
                && physical_area.loc.x + physical_area.size.w <= output_size.w
                && physical_area.loc.y + physical_area.size.h <= output_size.h,
            "screenshot area is outside the output"
        );

        let ctx = RenderCtx {
            renderer,
            target: RenderTarget::ScreenCapture,
            intent: RenderIntent::Normal,
            xray: None,
        };
        let elements = self.render_to_vec(ctx, output, false);
        let pixels = render_to_vec(
            renderer,
            output_size,
            scale,
            Transform::Normal,
            Fourcc::Abgr8888,
            elements.iter().rev(),
        )?;

        let source_stride = output_size.w as usize * 4;
        let target_stride = physical_area.size.w as usize * 4;
        let mut cropped = Vec::with_capacity(target_stride * physical_area.size.h as usize);
        for row in physical_area.loc.y..physical_area.loc.y + physical_area.size.h {
            let start = row as usize * source_stride + physical_area.loc.x as usize * 4;
            cropped.extend_from_slice(&pixels[start..start + target_stride]);
        }

        self.save_screenshot_with_replies(
            physical_area.size,
            cropped,
            true,
            None,
            None,
            Some(path_reply),
        )
        .context("error saving screenshot area")
    }

    pub fn save_screenshot(
        &self,
        size: Size<i32, Physical>,
        pixels: Vec<u8>,
        write_to_disk: bool,
        path_arg: Option<String>,
    ) -> anyhow::Result<()> {
        self.save_screenshot_with_reply(size, pixels, write_to_disk, path_arg, None)
    }

    pub fn save_screenshot_with_reply(
        &self,
        size: Size<i32, Physical>,
        pixels: Vec<u8>,
        write_to_disk: bool,
        path_arg: Option<String>,
        ipc_reply: Option<ScreenshotReplySender>,
    ) -> anyhow::Result<()> {
        self.save_screenshot_with_replies(size, pixels, write_to_disk, path_arg, ipc_reply, None)
    }

    pub fn save_screenshot_with_replies(
        &self,
        size: Size<i32, Physical>,
        pixels: Vec<u8>,
        write_to_disk: bool,
        path_arg: Option<String>,
        ipc_reply: Option<ScreenshotReplySender>,
        path_reply: Option<ScreenshotPathReplySender>,
    ) -> anyhow::Result<()> {
        let must_write = write_to_disk || path_reply.is_some();
        let mut path = must_write
            .then(|| {
                // When given an explicit path, don't try to strftime it or create parents.
                path_arg.map(|p| (PathBuf::from(p), false)).or_else(|| {
                    match make_screenshot_path(&self.config.borrow()) {
                        Ok(path) => path.map(|p| (p, true)),
                        Err(err) => {
                            warn!("error making screenshot path: {err:?}");
                            None
                        }
                    }
                })
            })
            .flatten();

        if must_write && path.is_none() {
            path = Some((
                env::temp_dir().join(format!(
                    "niri-portal-screenshot-{:016x}.png",
                    fastrand::u64(..)
                )),
                false,
            ));
        }

        // Prepare to set the encoded image as our clipboard selection. This must be done from the
        // main thread.
        let (tx, rx) = calloop::channel::sync_channel::<Arc<[u8]>>(1);
        self.event_loop
            .insert_source(rx, move |event, _, state| match event {
                calloop::channel::Event::Msg(buf) => {
                    set_data_device_selection(
                        &state.niri.display_handle,
                        &state.niri.seat,
                        vec![String::from("image/png")],
                        buf.clone(),
                    );
                }
                calloop::channel::Event::Closed => (),
            })
            .unwrap();

        // Prepare to send screenshot completion event back to main thread.
        let (event_tx, event_rx) = calloop::channel::sync_channel::<Option<String>>(1);
        self.event_loop
            .insert_source(event_rx, move |event, _, state| match event {
                calloop::channel::Event::Msg(path) => {
                    state.ipc_screenshot_taken(path);
                }
                calloop::channel::Event::Closed => (),
            })
            .unwrap();

        // Encode and save the image in a thread as it's slow.
        thread::spawn(move || {
            let mut buf = vec![];

            let w = std::io::Cursor::new(&mut buf);
            if let Err(err) = write_png_rgba8(w, size.w as u32, size.h as u32, &pixels) {
                warn!("error encoding screenshot image: {err:?}");
                if let Some(ipc_reply) = ipc_reply {
                    let _ = ipc_reply
                        .send_blocking(Err(format!("error encoding screenshot image: {err}")));
                }
                if let Some(path_reply) = path_reply {
                    let _ = path_reply.send_blocking(Err(ScreenshotPortalError::Failed(format!(
                        "error encoding screenshot image: {err}"
                    ))));
                }
                return;
            }

            let buf: Arc<[u8]> = Arc::from(buf.into_boxed_slice());
            let _ = tx.send(buf.clone());

            let mut image_path = None;
            let mut save_error = None;

            if let Some((path, create_parent)) = path {
                debug!("saving screenshot to {path:?}");

                if create_parent {
                    if let Some(parent) = path.parent() {
                        // Relative paths with one component, i.e. "test.png", have Some("") parent.
                        if !parent.as_os_str().is_empty() {
                            if let Err(err) = std::fs::create_dir_all(parent) {
                                if err.kind() != std::io::ErrorKind::AlreadyExists {
                                    warn!("error creating screenshot directory: {err:?}");
                                }
                            }
                        }
                    }
                }

                match std::fs::write(&path, &*buf) {
                    Ok(()) => image_path = Some(path),
                    Err(err) => {
                        warn!("error saving screenshot image: {err:?}");
                        save_error = Some(format!("error saving screenshot image: {err}"));
                    }
                }
            } else {
                debug!("not saving screenshot to disk");
            }

            #[cfg(feature = "dbus")]
            if let Err(err) = crate::utils::show_screenshot_notification(image_path.as_deref()) {
                warn!("error showing screenshot notification: {err:?}");
            }

            // Send screenshot completion event.
            let path_string = image_path
                .as_ref()
                .and_then(|p| p.to_str())
                .map(|s| s.to_owned());
            let _ = event_tx.send(path_string);

            if let Some(ipc_reply) = ipc_reply {
                let _ = ipc_reply.send_blocking(Ok(buf));
            }
            if let Some(path_reply) = path_reply {
                let result = image_path.ok_or_else(|| {
                    ScreenshotPortalError::Failed(
                        save_error.unwrap_or_else(|| String::from("screenshot was not saved")),
                    )
                });
                let _ = path_reply.send_blocking(result);
            }
        });

        Ok(())
    }

    #[cfg(feature = "dbus")]
    pub fn screenshot_all_outputs(
        &mut self,
        renderer: &mut GlesRenderer,
        include_pointer: bool,
        path_reply: ScreenshotPathReplySender,
    ) -> anyhow::Result<()> {
        use smithay::backend::renderer::{Bind as _, ExportMem as _};

        use crate::render_helpers::copy_framebuffer;
        use crate::render_helpers::texture::TextureRenderElement;

        let _span = tracy_client::span!("Niri::screenshot_all_outputs");

        self.update_render_elements(None);

        // Screenshot with the highest scale among outputs.
        let screenshot_scale = self
            .global_space
            .outputs()
            .map(|output| output.current_scale().fractional_scale())
            .max_by(f64::total_cmp)
            .context("no outputs")?;

        // Render each output to a separate texture.
        //
        // Rendering everything at once doesn't quite work because elements don't like rescaling
        // (need to investigate this at some point), and even if it worked fine, it would result in
        // various 1 px jank.
        let mut textures = Vec::new();
        for output in self.global_space.outputs() {
            let loc = self.global_space.output_geometry(output).unwrap().loc;

            let size = output.current_mode().unwrap().size;
            let transform = output.current_transform();
            let size = transform.transform_size(size);

            let scale = output.current_scale().fractional_scale();
            let ctx = RenderCtx {
                renderer,
                target: RenderTarget::ScreenCapture,
                intent: RenderIntent::Normal,
                xray: None,
            };
            let elements = self.render_to_vec(ctx, output, include_pointer);

            let (texture, _sync) = render_to_texture(
                renderer,
                size,
                Scale::from(scale),
                Transform::Normal,
                Fourcc::Abgr8888,
                elements.iter().rev(),
            )
            .context("error rendering")?;

            set_sdr_capture_blend(renderer, self.output_capture_reference_luminance(&output));
            let buffer = TextureBuffer::from_texture(
                renderer,
                texture,
                scale,
                Transform::Normal,
                Vec::new(),
            );
            let elem = TextureRenderElement::from_texture_buffer(
                buffer,
                loc.to_f64(),
                1.,
                None,
                None,
                Kind::Unspecified,
            );

            textures.push(elem);
        }

        // Now combine everything together.
        let (mut texture, _sync, geo) = render_to_encompassing_texture(
            renderer,
            Scale::from(screenshot_scale),
            Transform::Normal,
            Fourcc::Abgr8888,
            &textures,
        )
        .context("error rendering")?;

        // FIXME: unfortunate second bind.
        let target = renderer
            .bind(&mut texture)
            .context("error binding texture")?;
        let mapping = copy_framebuffer(renderer, &target, Fourcc::Abgr8888)
            .context("error copying framebuffer")?;
        let copy = renderer
            .map_texture(&mapping)
            .context("error mapping texture")?;
        let pixels = copy.to_vec();

        self.save_screenshot_with_replies(geo.size, pixels, true, None, None, Some(path_reply))
            .context("error saving screenshot")
    }

    pub fn clear_input_state(&mut self) {
        self.suppressed_keys.clear();
        self.suppressed_buttons.clear();
        self.pending_release_binds.clear();
        self.pending_mouse_release_binds.clear();
        self.pending_tablet_release_binds.clear();

        // Stop ongoing key repeat if any.
        if let Some(token) = self.bind_repeat_timer.take() {
            self.event_loop.remove(token);
        }
    }

    pub fn should_ignore_power_key(&self) -> bool {
        self.ignore_power_key_until
            .is_some_and(|until| get_monotonic_time() < until)
    }

    pub fn is_locked(&self) -> bool {
        match self.lock_state {
            LockState::Unlocked | LockState::WaitingForSurfaces { .. } => false,
            LockState::Locking(_) | LockState::Locked(_) => true,
        }
    }

    pub fn lock(&mut self, confirmation: SessionLocker) {
        // Check if another client is in the process of locking.
        if matches!(self.lock_state, LockState::WaitingForSurfaces { .. }) {
            // If the client is dead, this will refuse a new one, but that's fine since this state
            // can only persist for the 1 second deadline.
            info!("refusing lock as another client is currently locking");
            return;
        }

        // We might get stuck in Locking(_) for a while when the TTY is inactive.
        if let LockState::Locking(cur_conf) = &self.lock_state {
            if cur_conf.ext_session_lock().is_alive() {
                info!("refusing lock as another client is currently locking");
                return;
            }

            // If the client had died, continue with the new lock.
            info!("locking session (replacing existing dead lock)");

            // The screens have not been blanked yet, go to Locking.
            self.lock_state = LockState::Locking(confirmation);
            return;
        }

        // Check if we're already locked with an active client.
        if let LockState::Locked(lock) = &self.lock_state {
            if lock.is_alive() {
                info!("refusing lock as already locked with an active client");
                return;
            }

            // If the client had died, continue with the new lock.
            info!("locking session (replacing existing dead lock)");

            // Since the session was already locked, we know that the outputs are blanked, and
            // can lock right away.
            let lock = confirmation.ext_session_lock().clone();
            confirmation.lock();
            self.lock_state = LockState::Locked(lock);

            return;
        }

        info!("locking session");

        // If we have outputs, we need to redraw them before locking. But before we do that,
        // let's wait for the lock surfaces.
        //
        // Give them a second; swaylock can take its time to paint a big enough image.
        let timer = Timer::from_duration(Duration::from_millis(1000));
        let deadline_token = self
            .event_loop
            .insert_source(timer, |_, _, state| {
                trace!("lock deadline expired, continuing");
                state.niri.continue_to_locking();
                TimeoutAction::Drop
            })
            .unwrap();

        self.lock_state = LockState::WaitingForSurfaces {
            confirmation,
            deadline_token,
        };

        // If there are no outputs, we can lock right away.
        //
        // This does mean the deadline timer above is immediately removed, but it's a rare case,
        // and consolidating the locking code into one place is worth it.
        if self.output_state.is_empty() {
            self.continue_to_locking();
        }
    }

    pub fn maybe_continue_to_locking(&mut self) {
        if !matches!(self.lock_state, LockState::WaitingForSurfaces { .. }) {
            // Not waiting.
            return;
        }

        // Check if there are any outputs whose lock surfaces had not had a commit yet.
        for state in self.output_state.values() {
            let Some(surface) = &state.lock_surface else {
                // Surface not created yet.
                return;
            };

            if !is_mapped(surface.wl_surface()) {
                return;
            }
        }

        // All good.
        trace!("lock surfaces are ready, continuing");
        self.continue_to_locking();
    }

    fn continue_to_locking(&mut self) {
        match mem::take(&mut self.lock_state) {
            LockState::WaitingForSurfaces {
                confirmation,
                deadline_token,
            } => {
                self.event_loop.remove(deadline_token);

                self.screenshot_ui.close();
                #[cfg(feature = "xdp-gnome-screencast")]
                self.screen_cast_picker.cancel_immediately();
                self.cursor_manager
                    .set_cursor_image(CursorImageStatus::default_named());
                self.cancel_mru();

                // I don't like this being asynchronous, but it would be a bit involved to move
                // this whole function to State. This should do for now.
                self.event_loop.insert_idle(|state| {
                    state.cancel_pointing_grabs();
                });

                if self.output_state.is_empty() {
                    // There are no outputs, lock the session right away.
                    let lock = confirmation.ext_session_lock().clone();
                    confirmation.lock();
                    self.lock_state = LockState::Locked(lock);
                } else {
                    // There are outputs which we need to redraw before locking.
                    self.lock_state = LockState::Locking(confirmation);
                    self.queue_redraw_all();
                }
            }
            other => {
                error!("continue_to_locking() called with wrong lock state: {other:?}",);
                self.lock_state = other;
            }
        }
    }

    pub fn unlock(&mut self) {
        info!("unlocking session");

        let prev = mem::take(&mut self.lock_state);
        if let LockState::WaitingForSurfaces { deadline_token, .. } = prev {
            self.event_loop.remove(deadline_token);
        }

        for output_state in self.output_state.values_mut() {
            output_state.lock_surface = None;
        }
        self.queue_redraw_all();
    }

    #[cfg(feature = "dbus")]
    fn update_locked_hint(&mut self) {
        use std::sync::LazyLock;

        if !self.is_session_instance {
            return;
        }

        static XDG_SESSION_ID: LazyLock<Option<String>> = LazyLock::new(|| {
            let id = std::env::var("XDG_SESSION_ID").ok();
            if id.is_none() {
                warn!(
                    "env var 'XDG_SESSION_ID' is unset or invalid; logind LockedHint won't be set"
                );
            }
            id
        });

        let Some(session_id) = &*XDG_SESSION_ID else {
            return;
        };

        fn call(session_id: &str, locked: bool) -> anyhow::Result<()> {
            let conn = zbus::blocking::Connection::system()
                .context("error connecting to the system bus")?;

            let message = conn
                .call_method(
                    Some("org.freedesktop.login1"),
                    "/org/freedesktop/login1",
                    Some("org.freedesktop.login1.Manager"),
                    "GetSession",
                    &(session_id),
                )
                .context("failed to call GetSession")?;

            let message_body = message.body();
            let session_path: zbus::zvariant::ObjectPath = message_body
                .deserialize()
                .context("failed to deserialize GetSession reply")?;

            conn.call_method(
                Some("org.freedesktop.login1"),
                session_path,
                Some("org.freedesktop.login1.Session"),
                "SetLockedHint",
                &(locked),
            )
            .context("failed to call SetLockedHint")?;

            Ok(())
        }

        // Consider only the fully locked state here. When using the locked hint with sleep
        // inhibitor tools, we want to allow sleep only after the screens are fully cleared with
        // the lock screen, which corresponds to the Locked state.
        let locked = matches!(self.lock_state, LockState::Locked(_));

        if self.locked_hint.is_some_and(|h| h == locked) {
            return;
        }

        self.locked_hint = Some(locked);

        let res = thread::Builder::new()
            .name("Logind LockedHint Updater".to_owned())
            .spawn(move || {
                let _span = tracy_client::span!("LockedHint");

                if let Err(err) = call(session_id, locked) {
                    warn!("failed to set logind LockedHint: {err:?}");
                }
            });

        if let Err(err) = res {
            warn!("error spawning a thread to set logind LockedHint: {err:?}");
        }
    }

    pub fn new_lock_surface(&mut self, surface: LockSurface, output: &Output) {
        let lock = match &self.lock_state {
            LockState::Unlocked => {
                error!("tried to add a lock surface on an unlocked session");
                return;
            }
            LockState::WaitingForSurfaces { confirmation, .. } => confirmation.ext_session_lock(),
            LockState::Locking(confirmation) => confirmation.ext_session_lock(),
            LockState::Locked(lock) => lock,
        };

        if lock.client() != surface.wl_surface().client() {
            debug!("ignoring lock surface from an unrelated client");
            return;
        }

        if lock != surface.ext_session_lock() {
            debug!("ignoring lock surface from an unrelated lock instance");
            return;
        }

        let Some(output_state) = self.output_state.get_mut(output) else {
            error!("missing output state");
            return;
        };

        output_state.lock_surface = Some(surface);
    }

    /// Activates the pointer constraint if necessary according to the current pointer contents.
    ///
    /// Make sure the pointer location and contents are up to date before calling this.
    pub fn maybe_activate_pointer_constraint(&self) {
        let Some((surface, surface_loc)) = &self.pointer_contents.surface else {
            return;
        };

        let pointer = self.seat.get_pointer().unwrap();
        if Some(surface) != pointer.current_focus().as_ref() {
            return;
        }

        with_pointer_constraint(surface, &pointer, |constraint| {
            let Some(constraint) = constraint else { return };

            if constraint.is_active() {
                return;
            }

            // Constraint does not apply if not within region.
            if let Some(region) = constraint.region() {
                let pointer_pos = pointer.current_location();
                let pos_within_surface = pointer_pos - *surface_loc;
                if !region.contains(pos_within_surface.to_i32_round()) {
                    return;
                }
            }

            constraint.activate();
        });
    }

    pub fn focus_layer_surface_if_on_demand(&mut self, surface: Option<LayerSurface>) {
        if let Some(surface) = surface {
            if surface.cached_state().keyboard_interactivity
                == wlr_layer::KeyboardInteractivity::OnDemand
            {
                if self.layer_shell_on_demand_focus.as_ref() != Some(&surface) {
                    self.layer_shell_on_demand_focus = Some(surface);

                    // FIXME: granular.
                    self.queue_redraw_all();
                }

                return;
            }
        }

        // Something else got clicked, clear on-demand layer-shell focus.
        if self.layer_shell_on_demand_focus.is_some() {
            self.layer_shell_on_demand_focus = None;

            // FIXME: granular.
            self.queue_redraw_all();
        }
    }

    /// Tries to find and return the root shell surface for a given surface.
    ///
    /// I.e. for popups, this function will try to find the parent toplevel or layer surface. For
    /// regular subsurfaces, it will find the root surface.
    pub fn find_root_shell_surface(&self, surface: &WlSurface) -> WlSurface {
        let Some(root) = self.root_surface.get(surface) else {
            return surface.clone();
        };

        if let Some(popup) = self.popups.find_popup(root) {
            return find_popup_root_surface(&popup).unwrap_or_else(|_| root.clone());
        }

        root.clone()
    }

    #[cfg(feature = "dbus")]
    pub fn on_ipc_outputs_changed(&self) {
        let _span = tracy_client::span!("Niri::on_ipc_outputs_changed");

        let Some(dbus) = &self.dbus else { return };
        let Some(conn_display_config) = dbus.conn_display_config.clone() else {
            return;
        };

        let res = thread::Builder::new()
            .name("DisplayConfig MonitorsChanged Emitter".to_owned())
            .spawn(move || {
                use crate::dbus::mutter_display_config::DisplayConfig;
                let _span = tracy_client::span!("MonitorsChanged");
                let iface = match conn_display_config
                    .object_server()
                    .interface::<_, DisplayConfig>("/org/gnome/Mutter/DisplayConfig")
                {
                    Ok(iface) => iface,
                    Err(err) => {
                        warn!("error getting DisplayConfig interface: {err:?}");
                        return;
                    }
                };

                async_io::block_on(async move {
                    if let Err(err) = DisplayConfig::monitors_changed(iface.signal_emitter()).await
                    {
                        warn!("error emitting MonitorsChanged: {err:?}");
                    }
                });
            });

        if let Err(err) = res {
            warn!("error spawning a thread to send MonitorsChanged: {err:?}");
        }
    }

    /// Moves the grid focus to the cell under the pointer as the pointer moves.
    ///
    /// Call this before the pointer moves to `new_pos`, with `under` the contents there.
    pub fn handle_grid_focus_follows_mouse(
        &mut self,
        new_pos: Point<f64, Logical>,
        under: &PointContents,
    ) {
        let ffm = self.config.borrow().grid_overview.focus_follows_mouse;
        let Some(ffm) = ffm.filter(|_| self.layout.is_grid_overview_open()) else {
            self.grid_mouse_focus = GridMouseFocus::default();
            return;
        };

        // Drags and the MRU switcher own the pointer.
        let pointer = self.seat.get_pointer().unwrap();
        if pointer.is_grabbed() || self.window_mru_ui.is_open() {
            return;
        }

        let old_pos = pointer.current_location();
        let open_count = self.layout.grid_overview_open_count();
        let focus = self.layout.grid_focused_window_id();

        let state = &mut self.grid_mouse_focus;
        if state.open_count != open_count || state.focus != focus {
            // A new grid, or the focus was set some other way since the last motion.
            state.open_count = open_count;
            state.focus = focus.clone();
            state.anchor = Some(old_pos);
        }

        if let Some(anchor) = state.anchor {
            let delta = new_pos - anchor;
            if delta.x.hypot(delta.y) < ffm.min_distance() {
                return;
            }
            state.anchor = None;
        }

        // Over a gap or over a window that isn't in the grid, the focus stays where it is.
        let Some((window, _)) = &under.window else {
            return;
        };
        if focus.as_ref() == Some(window) || !self.layout.window_is_in_open_grid_overview(window) {
            return;
        }

        if self.layout.focus_grid_cell_for_window(window) {
            self.grid_mouse_focus.focus = self.layout.grid_focused_window_id();
            self.queue_redraw_all();
        }
    }

    pub fn handle_focus_follows_mouse(
        &mut self,
        prev_location: Point<f64, Logical>,
        new_focus: &PointContents,
    ) {
        let Some(ffm) = self.config.borrow().input.focus_follows_mouse else {
            return;
        };

        if self.window_mru_ui.is_open() {
            return;
        }

        // Recompute the current pointer focus because we don't update it during animations.
        let current_focus = self.contents_under(prev_location);

        if let Some(output) = &new_focus.output {
            if current_focus.output.as_ref() != Some(output) {
                self.layout.focus_output(output);
            }
        }

        // Skip focusing the window/layer when outputs-only=true
        if let Some(true) = ffm.outputs_only {
            return;
        }

        if let Some(window) = &new_focus.window {
            // Like in the overview, hovering grid cells doesn't focus them: that would activate
            // windows behind the grid without the grid focus following.
            if !self.layout.is_overview_open()
                && !self.layout.window_is_in_open_grid_overview(&window.0)
                && current_focus.window.as_ref() != Some(window)
            {
                let (window, hit) = window;

                // Don't trigger focus-follows-mouse over the tab indicator.
                if matches!(
                    hit,
                    HitType::Activate {
                        is_tab_indicator: true
                    }
                ) {
                    return;
                }

                if !self.layout.should_trigger_focus_follows_mouse_on(window) {
                    return;
                }

                if let Some(threshold) = ffm.max_scroll_amount {
                    if self.layout.scroll_amount_to_activate(window) > threshold.0 {
                        return;
                    }
                }

                self.layout.activate_window_without_raising(window);
                self.layer_shell_on_demand_focus = None;
            }
        }

        if let Some(layer) = &new_focus.layer {
            if current_focus.layer.as_ref() != Some(layer) {
                self.layer_shell_on_demand_focus = Some(layer.clone());
            }
        }
    }

    pub fn do_screen_transition(&mut self, renderer: &mut GlesRenderer, delay_ms: Option<u16>) {
        let _span = tracy_client::span!("Niri::do_screen_transition");

        self.update_render_elements(None);

        let textures: Vec<_> = self
            .output_state
            .keys()
            .cloned()
            .filter_map(|output| {
                let size = output.current_mode().unwrap().size;
                let transform = output.current_transform();

                let scale = Scale::from(output.current_scale().fractional_scale());
                let targets = [
                    RenderTarget::Output,
                    RenderTarget::Screencast,
                    RenderTarget::ScreenCapture,
                ];
                let textures = targets.map(|target| {
                    let ctx = RenderCtx {
                        renderer,
                        target,
                        intent: RenderIntent::Normal,
                        xray: None,
                    };
                    let elements = self.render_to_vec(ctx, &output, false);
                    let elements = elements.iter().rev();

                    let res = render_to_texture(
                        renderer,
                        size,
                        scale,
                        transform,
                        Fourcc::Abgr8888,
                        elements,
                    );

                    if let Err(err) = &res {
                        warn!("error rendering output {}: {err:?}", output.name());
                    }

                    res
                });

                if textures.iter().any(|res| res.is_err()) {
                    return None;
                }

                let textures = textures.map(|res| {
                    let texture = res.unwrap().0;
                    TextureBuffer::from_texture(
                        renderer,
                        texture,
                        scale,
                        transform,
                        Vec::new(), // We want windows below to get frame callbacks.
                    )
                });

                Some((output, textures))
            })
            .collect();

        let delay = delay_ms.map_or(screen_transition::DELAY, |d| {
            Duration::from_millis(u64::from(d))
        });

        for (output, from_texture) in textures {
            let state = self.output_state.get_mut(&output).unwrap();
            state.screen_transition = Some(ScreenTransition::new(
                from_texture,
                delay,
                self.clock.clone(),
            ));
        }

        // We don't actually need to queue a redraw because the point is to freeze the screen for a
        // bit, and even if the delay was zero, we're drawing the same contents anyway.
    }

    pub fn recompute_window_rules(&mut self) {
        let _span = tracy_client::span!("Niri::recompute_window_rules");

        let changed = {
            let window_rules = &self.config.borrow().window_rules;

            for unmapped in self.unmapped_windows.values_mut() {
                let new_rules = ResolvedWindowRules::compute(
                    window_rules,
                    WindowRef::Unmapped(unmapped),
                    self.is_at_startup,
                );
                if let InitialConfigureState::Configured { rules, .. } = &mut unmapped.state {
                    *rules = new_rules;
                }
            }

            let mut windows = vec![];
            self.layout.with_windows_mut(|mapped, _| {
                if mapped.recompute_window_rules(window_rules, self.is_at_startup) {
                    windows.push(mapped.window.clone());
                }
            });
            let changed = !windows.is_empty();
            for win in windows {
                self.layout.update_window(&win, None);
            }
            changed
        };

        if changed {
            // FIXME: granular.
            self.queue_redraw_all();
        }
    }

    pub fn recompute_layer_rules(&mut self) {
        let _span = tracy_client::span!("Niri::recompute_layer_rules");

        let mut changed = false;
        {
            let config = self.config.borrow();
            let rules = &config.layer_rules;

            for mapped in self.mapped_layer_surfaces.values_mut() {
                if mapped.recompute_layer_rules(rules, self.is_at_startup) {
                    changed = true;
                    mapped.update_config(&config);
                }
            }
        }

        if changed {
            // FIXME: granular.
            self.queue_redraw_all();
        }
    }

    pub fn reset_pointer_inactivity_timer(&mut self) {
        if self.pointer_inactivity_timer_got_reset {
            return;
        }

        let _span = tracy_client::span!("Niri::reset_pointer_inactivity_timer");

        if let Some(token) = self.pointer_inactivity_timer.take() {
            self.event_loop.remove(token);
        }

        let Some(timeout_ms) = self.config.borrow().cursor.hide_after_inactive_ms else {
            return;
        };

        let duration = Duration::from_millis(timeout_ms as u64);
        let timer = Timer::from_duration(duration);
        let token = self
            .event_loop
            .insert_source(timer, move |_, _, state| {
                state.niri.pointer_inactivity_timer = None;

                // If the pointer is already invisible, don't reset it back to Hidden causing one
                // frame of hover.
                if state.niri.pointer_visibility.is_visible() {
                    state.niri.pointer_visibility = PointerVisibility::Hidden;
                    state.niri.queue_redraw_all();
                }

                TimeoutAction::Drop
            })
            .unwrap();
        self.pointer_inactivity_timer = Some(token);

        self.pointer_inactivity_timer_got_reset = true;
    }

    pub fn notify_activity(&mut self) {
        if self.notified_activity_this_iteration {
            return;
        }

        let _span = tracy_client::span!("Niri::notify_activity");

        self.idle_notifier_state.notify_activity(&self.seat);

        self.notified_activity_this_iteration = true;
    }

    pub fn close_mru(&mut self, close_request: MruCloseRequest) -> Option<Window> {
        if !self.window_mru_ui.is_open() {
            return None;
        }
        self.queue_redraw_all();

        let id = self.window_mru_ui.close(close_request)?;
        self.find_window_by_id(id)
    }

    pub fn cancel_mru(&mut self) {
        self.close_mru(MruCloseRequest::Cancel);
    }

    /// Apply a pending MRU commit immediately.
    ///
    /// Called for example on keyboard events that reach the active window, which immediately adds
    /// it to the MRU.
    pub fn mru_apply_keyboard_commit(&mut self) {
        let Some(pending) = self.pending_mru_commit.take() else {
            return;
        };
        self.event_loop.remove(pending.token);

        if let Some(window) = self
            .layout
            .workspaces_mut()
            .flat_map(|ws| ws.windows_mut())
            .find(|w| w.id() == pending.id)
        {
            window.set_focus_timestamp(pending.stamp);
        }
    }

    pub fn queue_redraw_mru_output(&mut self) {
        if let Some(output) = self.window_mru_ui.output().cloned() {
            self.queue_redraw(&output);
        }
    }
}

pub struct NewClient {
    pub client: UnixStream,
    pub restricted: bool,
    pub credentials_unknown: bool,
}

pub struct ClientState {
    pub compositor_state: CompositorClientState,
    pub can_view_decoration_globals: bool,
    pub primary_selection_disabled: bool,
    /// Whether this client is denied from the restricted protocols such as security-context.
    pub restricted: bool,
    /// We cannot retrieve this client's socket credentials.
    pub credentials_unknown: bool,
    /// Whether the agent seat global is hidden from this client.
    #[cfg(feature = "agent")]
    pub hide_agent_seat: bool,
    /// Whether this client connected through the agent socket.
    #[cfg(feature = "agent")]
    pub agent_client: bool,
}

impl ClientData for ClientState {
    fn initialized(&self, _client_id: ClientId) {}
    fn disconnected(&self, _client_id: ClientId, _reason: DisconnectReason) {}
}

/// Searches a surface and its subsurfaces for a committed HDR image description, returning the
/// first one found.
///
/// Clients differ in where they attach the description: mpv attaches it to the toplevel surface
/// itself, while winewayland (Proton) presents Vulkan content on a subsurface and attaches it
/// there.
fn surface_tree_hdr_description(surface: &WlSurface) -> Option<ImageDescription> {
    let mut found = None;
    with_surface_tree_downward(
        surface,
        (),
        |_, _, _| TraversalAction::DoChildren(()),
        |_, states, _| {
            if found.is_none() {
                // The surface's states are already locked by the traversal, so read the cached
                // state through them rather than via get_surface_description() (which would
                // re-lock and deadlock).
                let mut guard = states
                    .cached_state
                    .get::<ColorManagementSurfaceCachedState>();
                if let Some(desc) = guard.current().description {
                    if desc.is_hdr() {
                        found = Some(desc);
                    }
                }
            }
        },
        |_, _, _| true,
    );
    found
}

fn scale_relocate_crop<E: Element>(
    elem: E,
    output_scale: Scale<f64>,
    zoom: f64,
    ws_geo: Rectangle<f64, Logical>,
) -> Option<CropRenderElement<RelocateRenderElement<RescaleRenderElement<E>>>> {
    let ws_geo = ws_geo.to_physical_precise_round(output_scale);
    let elem = RescaleRenderElement::from_element(elem, Point::from((0, 0)), zoom);
    let elem = RelocateRenderElement::from_element(elem, ws_geo.loc, Relocate::Relative);
    CropRenderElement::from_element(elem, output_scale, ws_geo)
}

niri_render_elements! {
    PointerRenderElements<R> => {
        Wayland = BlendSurfaceRenderElement<R>,
        NamedPointer = MemoryRenderBufferRenderElement<R>,
        RescaledWayland = RescaleRenderElement<BlendSurfaceRenderElement<R>>,
        RescaledNamedPointer = RescaleRenderElement<MemoryRenderBufferRenderElement<R>>,
    }
}

niri_render_elements! {
    WindowCaptureRenderElement<R> => {
        Window = WindowCastRenderElements<R>,
        Pointer = RelocateRenderElement<PointerRenderElements<R>>,
    }
}

niri_render_elements! {
    WindowScreenshotRenderElement<R> => {
        Layout = LayoutElementRenderElement<R>,
        Pointer = RelocateRenderElement<PointerRenderElements<R>>,
    }
}

niri_render_elements! {
    OutputRenderElements<R> => {
        Monitor = MonitorRenderElement<R>,
        RescaledTile = RescaleRenderElement<TileRenderElement<R>>,
        LayerSurface = LayerSurfaceRenderElement<R>,
        RelocatedLayerSurface = CropRenderElement<RelocateRenderElement<RescaleRenderElement<
            LayerSurfaceRenderElement<R>
        >>>,
        RelocatedColor = CropRenderElement<RelocateRenderElement<RescaleRenderElement<
            SolidColorRenderElement
        >>>,
        Pointer = PointerRenderElements<R>,
        Wayland = BlendSurfaceRenderElement<R>,
        SolidColor = SolidColorRenderElement,
        ScreenshotUi = ScreenshotUiRenderElement,
        ScreenCastPicker = ScreenCastPickerRenderElement<R>,
        WindowMruUi = WindowMruUiRenderElement<R>,
        ExitConfirmDialog = ExitConfirmDialogRenderElement,
        Texture = PrimaryGpuTextureRenderElement,
        // Used for the CPU-rendered panels.
        RelocatedMemoryBuffer = RelocateRenderElement<MemoryRenderBufferRenderElement<R>>,
        Magnified = RescaleRenderElement<Box<OutputRenderElements<R>>>,
    }
}

impl<R: NiriRenderer> smithay::backend::renderer::element::Element
    for Box<OutputRenderElements<R>>
{
    fn id(&self) -> &smithay::backend::renderer::element::Id {
        (**self).id()
    }

    fn current_commit(&self) -> smithay::backend::renderer::utils::CommitCounter {
        (**self).current_commit()
    }

    fn geometry(
        &self,
        scale: smithay::utils::Scale<f64>,
    ) -> smithay::utils::Rectangle<i32, smithay::utils::Physical> {
        (**self).geometry(scale)
    }

    fn transform(&self) -> smithay::utils::Transform {
        (**self).transform()
    }

    fn src(&self) -> smithay::utils::Rectangle<f64, smithay::utils::Buffer> {
        (**self).src()
    }

    fn damage_since(
        &self,
        scale: smithay::utils::Scale<f64>,
        commit: Option<smithay::backend::renderer::utils::CommitCounter>,
    ) -> smithay::backend::renderer::utils::DamageSet<i32, smithay::utils::Physical> {
        (**self).damage_since(scale, commit)
    }

    fn opaque_regions(
        &self,
        scale: smithay::utils::Scale<f64>,
    ) -> smithay::backend::renderer::utils::OpaqueRegions<i32, smithay::utils::Physical> {
        (**self).opaque_regions(scale)
    }

    fn alpha(&self) -> f32 {
        (**self).alpha()
    }

    fn kind(&self) -> smithay::backend::renderer::element::Kind {
        (**self).kind()
    }

    fn is_framebuffer_effect(&self) -> bool {
        (**self).is_framebuffer_effect()
    }
}

impl
    smithay::backend::renderer::element::RenderElement<
        smithay::backend::renderer::gles::GlesRenderer,
    > for Box<OutputRenderElements<smithay::backend::renderer::gles::GlesRenderer>>
{
    fn capture_framebuffer(
        &self,
        frame: &mut smithay::backend::renderer::gles::GlesFrame<'_, '_>,
        src: smithay::utils::Rectangle<f64, smithay::utils::Buffer>,
        dst: smithay::utils::Rectangle<i32, smithay::utils::Physical>,
        cache: &smithay::utils::user_data::UserDataMap,
    ) -> Result<(), smithay::backend::renderer::gles::GlesError> {
        smithay::backend::renderer::element::RenderElement::<
            smithay::backend::renderer::gles::GlesRenderer,
        >::capture_framebuffer(&**self, frame, src, dst, cache)
    }

    fn draw(
        &self,
        frame: &mut smithay::backend::renderer::gles::GlesFrame<'_, '_>,
        src: smithay::utils::Rectangle<f64, smithay::utils::Buffer>,
        dst: smithay::utils::Rectangle<i32, smithay::utils::Physical>,
        damage: &[smithay::utils::Rectangle<i32, smithay::utils::Physical>],
        opaque_regions: &[smithay::utils::Rectangle<i32, smithay::utils::Physical>],
        cache: Option<&smithay::utils::user_data::UserDataMap>,
    ) -> Result<(), smithay::backend::renderer::gles::GlesError> {
        smithay::backend::renderer::element::RenderElement::<
            smithay::backend::renderer::gles::GlesRenderer,
        >::draw(&**self, frame, src, dst, damage, opaque_regions, cache)
    }

    fn underlying_storage(
        &self,
        renderer: &mut smithay::backend::renderer::gles::GlesRenderer,
    ) -> Option<smithay::backend::renderer::element::UnderlyingStorage<'_>> {
        (**self).underlying_storage(renderer)
    }
}

impl<'render>
    smithay::backend::renderer::element::RenderElement<crate::backend::tty::TtyRenderer<'render>>
    for Box<OutputRenderElements<crate::backend::tty::TtyRenderer<'render>>>
{
    fn capture_framebuffer(
        &self,
        frame: &mut crate::backend::tty::TtyFrame<'render, '_, '_>,
        src: smithay::utils::Rectangle<f64, smithay::utils::Buffer>,
        dst: smithay::utils::Rectangle<i32, smithay::utils::Physical>,
        cache: &smithay::utils::user_data::UserDataMap,
    ) -> Result<(), crate::backend::tty::TtyRendererError<'render>> {
        smithay::backend::renderer::element::RenderElement::<
            crate::backend::tty::TtyRenderer<'render>,
        >::capture_framebuffer(&**self, frame, src, dst, cache)
    }

    fn draw(
        &self,
        frame: &mut crate::backend::tty::TtyFrame<'render, '_, '_>,
        src: smithay::utils::Rectangle<f64, smithay::utils::Buffer>,
        dst: smithay::utils::Rectangle<i32, smithay::utils::Physical>,
        damage: &[smithay::utils::Rectangle<i32, smithay::utils::Physical>],
        opaque_regions: &[smithay::utils::Rectangle<i32, smithay::utils::Physical>],
        cache: Option<&smithay::utils::user_data::UserDataMap>,
    ) -> Result<(), crate::backend::tty::TtyRendererError<'render>> {
        smithay::backend::renderer::element::RenderElement::<
            crate::backend::tty::TtyRenderer<'render>,
        >::draw(&**self, frame, src, dst, damage, opaque_regions, cache)
    }

    fn underlying_storage(
        &self,
        renderer: &mut crate::backend::tty::TtyRenderer<'render>,
    ) -> Option<smithay::backend::renderer::element::UnderlyingStorage<'_>> {
        (**self).underlying_storage(renderer)
    }
}

/// Returns how far one move-magnifier step moves the center across an output `size` pixels long,
/// for a step that is `step` of the visible area.
///
/// The magnifier center is the zoom pivot rather than the middle of the view: moving it by `d`
/// moves the view by `d * (1 - 1 / zoom)`. Dividing by that keeps a step at the same fraction of
/// the visible area at any zoom level.
fn magnifier_move_step(size: i32, zoom: f64, step: f64) -> f64 {
    let visible = f64::from(size) / zoom;
    visible * step / (1. - 1. / zoom)
}

#[cfg(feature = "xdp-gnome-screencast")]
fn should_render_screen_cast_picker(rendering_output: bool, intent: RenderIntent) -> bool {
    // Render the picker into screencasts and screen captures (screencopy, i.e. wf-recorder and
    // friends), but never into its own window/display previews.
    rendering_output || intent == RenderIntent::Normal
}

#[cfg(feature = "xdp-gnome-screencast")]
fn screen_cast_picker_preview_bounds(
    source_size: Size<f64, Logical>,
    factor: f64,
    source_scale: Scale<f64>,
) -> Rectangle<i32, Physical> {
    Rectangle::from_size(
        source_size
            .upscale(factor)
            .to_physical_precise_round(source_scale),
    )
}

#[cfg(all(test, feature = "xdp-gnome-screencast"))]
mod screen_cast_picker_preview_tests {
    use super::*;

    #[test]
    fn preview_bounds_keep_the_source_output_origin_and_scale() {
        let bounds =
            screen_cast_picker_preview_bounds(Size::from((1920., 1200.)), 0.25, Scale::from(1.5));

        assert_eq!(bounds, Rectangle::from_size(Size::from((720, 450))));
    }

    #[test]
    fn picker_is_visible_to_outputs_and_normal_captures_only() {
        assert!(should_render_screen_cast_picker(true, RenderIntent::Normal));
        assert!(should_render_screen_cast_picker(
            false,
            RenderIntent::Normal
        ));
        assert!(!should_render_screen_cast_picker(
            false,
            RenderIntent::PickerPreview
        ));
    }
}

#[cfg(test)]
mod magnifier_tests {
    use super::*;

    #[test]
    fn move_step_is_the_same_share_of_the_view_at_any_zoom() {
        let size = 2560;
        let step = 0.05;
        for zoom in [1.2, 2., 3., 10.] {
            // Zooming around pivot p shows the area starting at p * (1 - 1 / zoom).
            let view_x = |pivot: f64| pivot * (1. - 1. / zoom);

            let pivot = 1000.;
            let moved = view_x(pivot + magnifier_move_step(size, zoom, step)) - view_x(pivot);
            let visible = f64::from(size) / zoom;
            assert!((moved - visible * step).abs() < 1e-9, "zoom {zoom}");
        }
    }
}

/// Decide whether tearing may be enabled for a window.
///
/// `explicit` is the `allow-tearing` rule, `types` is `allow-tearing-content-type`, `client_hint` is
/// the window's `wp_tearing_control` async request and `content_type` is what the window declared
/// with `wp_content_type_v1`.
fn tearing_allowed(
    explicit: Option<bool>,
    types: Option<&[niri_config::TearingContentType]>,
    client_hint: bool,
    content_type: ContentType,
) -> bool {
    // An explicit rule always wins, in both directions.
    match explicit {
        Some(false) => return false,
        Some(true) => return true,
        None => {}
    }

    // Then a declared content type the rule accepts.
    if let Some(types) = types {
        if types.iter().any(|ty| content_type_allowed(*ty, content_type)) {
            return true;
        }
    }

    // Otherwise keep the stock behavior: only what the client asked for.
    client_hint
}

/// Map a declared content type to what the IPC protocol reports, where `None` means "not declared".
fn ipc_content_type(content_type: ContentType) -> Option<niri_ipc::ContentType> {
    match content_type {
        ContentType::None => None,
        ContentType::Game => Some(niri_ipc::ContentType::Game),
        ContentType::Video => Some(niri_ipc::ContentType::Video),
        ContentType::Photo => Some(niri_ipc::ContentType::Photo),
        // The protocol enum is non-exhaustive; unknown types are reported as not declared.
        _ => None,
    }
}

/// Whether a rule entry accepts the given declared content type.
fn content_type_allowed(rule: niri_config::TearingContentType, declared: ContentType) -> bool {
    matches!(
        (rule, declared),
        (niri_config::TearingContentType::Game, ContentType::Game)
            | (niri_config::TearingContentType::Video, ContentType::Video)
            | (niri_config::TearingContentType::Photo, ContentType::Photo)
    )
}

#[cfg(test)]
mod tearing_tests {
    use super::tearing_allowed;
    use niri_config::TearingContentType;
    use smithay::reexports::wayland_protocols::wp::content_type::v1::server::wp_content_type_v1::Type as ContentType;

    #[test]
    fn explicit_rules_win_over_content_type() {
        let types = [TearingContentType::Game];
        assert!(!tearing_allowed(Some(false), Some(&types), true, ContentType::Game));
        assert!(tearing_allowed(Some(true), None, false, ContentType::None));
    }

    #[test]
    fn content_types_allow_tearing_independently_of_the_bool() {
        let types = [TearingContentType::Game, TearingContentType::Video];
        // No allow-tearing, but a game or video declaration.
        assert!(tearing_allowed(None, Some(&types), false, ContentType::Game));
        assert!(tearing_allowed(None, Some(&types), false, ContentType::Video));
        // Declared types the rule does not list, or no declaration at all.
        assert!(!tearing_allowed(None, Some(&types), false, ContentType::Photo));
        assert!(!tearing_allowed(None, Some(&types), false, ContentType::None));
        // The client hint still works on its own.
        assert!(tearing_allowed(None, None, true, ContentType::None));
        assert!(!tearing_allowed(None, None, false, ContentType::Game));
    }
}
