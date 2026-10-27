# É10b: EQ page frame cost under callgrind

Method: `SONDER_BENCH_PAGE=Eq` editor_frame_cost run under callgrind with 1 and with 11 batches of 100 frames; per-frame instructions = difference / 1000 (setup and font atlas cancel out). Release build, Linux x86-64, same toolchain for both.

| | main (147c3bd) | PR #27 first push (9e31a1b) | PR #27 now |
|---|---|---|---|
| Ir per frame | 1 189 k | 1 527 k | 1 215 k (1.02× main) |

Script: `scripts/callgrind-editor.sh <checkout>`.

## Inclusive profile, 11 batches (main)

```
1,387,652,783 (100.0%)  PROGRAM TOTALS
1,386,709,935 (99.93%)  ./nptl/./nptl/pthread_create.c:start_thread [/usr/lib/x86_64-linux-gnu/libc.so.6]
1,386,633,543 (99.93%)  /rustc/2d8144b7880597b6e6d3dfd63a9a9efae3f533d3/library/std/src/sys/thread/unix.rs:<std::sys::thread::unix::Thread>::new::thread_start
1,386,629,504 (99.93%)  /rustc/2d8144b7880597b6e6d3dfd63a9a9efae3f533d3/library/alloc/src/boxed.rs:<std::sys::thread::unix::Thread>::new::thread_start
1,386,629,500 (99.93%)  /rustc/2d8144b7880597b6e6d3dfd63a9a9efae3f533d3/library/core/src/ops/function.rs:<std::thread::lifecycle::spawn_unchecked<test::run_test::{closure#1}, ()>::{closure#1} as core::ops::function::FnOnce<()>>::call_once::{shim:vtable#0}
1,386,629,474 (99.93%)  /rustc/2d8144b7880597b6e6d3dfd63a9a9efae3f533d3/library/std/src/thread/lifecycle.rs:<std::thread::lifecycle::spawn_unchecked<test::run_test::{closure#1}, ()>::{closure#1} as core::ops::function::FnOnce<()>>::call_once::{shim:vtable#0}
1,386,628,717 (99.93%)  /rustc/2d8144b7880597b6e6d3dfd63a9a9efae3f533d3/library/std/src/sys/backtrace.rs:std::sys::backtrace::__rust_begin_short_backtrace::<test::run_test::{closure#1}, ()>
1,386,628,509 (99.93%)  /rustc/2d8144b7880597b6e6d3dfd63a9a9efae3f533d3/library/test/src/lib.rs:std::sys::backtrace::__rust_begin_short_backtrace::<test::run_test::{closure#1}, ()>
1,386,628,508 (99.93%)  /rustc/2d8144b7880597b6e6d3dfd63a9a9efae3f533d3/library/test/src/lib.rs:test::run_test::{closure#0}
1,386,554,186 (99.92%)  /rustc/2d8144b7880597b6e6d3dfd63a9a9efae3f533d3/library/test/src/types.rs:test::run_test::{closure#0}
1,386,554,178 (99.92%)  /rustc/2d8144b7880597b6e6d3dfd63a9a9efae3f533d3/library/test/src/lib.rs:test::__rust_begin_short_backtrace::<core::result::Result<(), alloc::string::String>, fn() -> core::result::Result<(), alloc::string::String>>
1,386,554,169 (99.92%)  /rustc/2d8144b7880597b6e6d3dfd63a9a9efae3f533d3/library/core/src/ops/function.rs:test::__rust_begin_short_backtrace::<core::result::Result<(), alloc::string::String>, fn() -> core::result::Result<(), alloc::string::String>>
1,386,554,168 (99.92%)  /rustc/2d8144b7880597b6e6d3dfd63a9a9efae3f533d3/library/core/src/ops/function.rs:<ui::editor_frame_cost::{closure#0} as core::ops::function::FnOnce<()>>::call_once
1,381,994,987 (99.59%)  /home/claude/sonder-main/crates/mastering-ui/tests/ui.rs:<ui::editor_frame_cost::{closure#0} as core::ops::function::FnOnce<()>>::call_once
  797,902,679 (57.50%)  egui-0.34.3/src/context.rs:<egui::context::Context>::tessellate
  774,915,276 (55.84%)  epaint-0.34.3/src/tessellator.rs:<epaint::tessellator::Tessellator>::tessellate_shapes
  767,629,976 (55.32%)  epaint-0.34.3/src/tessellator.rs:<epaint::tessellator::Tessellator>::tessellate_clipped_shape
  743,310,159 (53.57%)  epaint-0.34.3/src/tessellator.rs:<epaint::tessellator::Tessellator>::tessellate_shape
  583,741,404 (42.07%)  egui-0.34.3/src/context.rs:<egui::context::Context>::run_ui_dyn
  583,329,071 (42.04%)  egui-0.34.3/src/context.rs:<egui::context::Context>::run_dyn
  544,903,186 (39.27%)  egui-0.34.3/src/context.rs:<egui::context::Context>::run_ui_dyn::{closure#1}
  540,485,247 (38.95%)  /home/claude/sonder-main/crates/mastering-ui/src/lib.rs:mastering_ui::draw
  537,212,956 (38.71%)  /home/claude/sonder-main/crates/mastering-ui/src/shell.rs:mastering_ui::shell::draw
  464,894,740 (33.50%)  /home/claude/sonder-main/crates/mastering-ui/tests/ui.rs:ui::editor_frame_cost::{closure#2}
  458,415,700 (33.04%)  epaint-0.34.3/src/tessellator.rs:epaint::tessellator::stroke_and_fill_path
```

## Inclusive profile, 11 batches (x8)

```
1,408,746,316 (100.0%)  PROGRAM TOTALS
1,407,799,607 (99.93%)  ./nptl/./nptl/pthread_create.c:start_thread [/usr/lib/x86_64-linux-gnu/libc.so.6]
1,407,727,333 (99.93%)  /rustc/2d8144b7880597b6e6d3dfd63a9a9efae3f533d3/library/std/src/sys/thread/unix.rs:<std::sys::thread::unix::Thread>::new::thread_start
1,407,723,294 (99.93%)  /rustc/2d8144b7880597b6e6d3dfd63a9a9efae3f533d3/library/alloc/src/boxed.rs:<std::sys::thread::unix::Thread>::new::thread_start
1,407,723,290 (99.93%)  /rustc/2d8144b7880597b6e6d3dfd63a9a9efae3f533d3/library/core/src/ops/function.rs:<std::thread::lifecycle::spawn_unchecked<test::run_test::{closure#1}, ()>::{closure#1} as core::ops::function::FnOnce<()>>::call_once::{shim:vtable#0}
1,407,723,264 (99.93%)  /rustc/2d8144b7880597b6e6d3dfd63a9a9efae3f533d3/library/std/src/thread/lifecycle.rs:<std::thread::lifecycle::spawn_unchecked<test::run_test::{closure#1}, ()>::{closure#1} as core::ops::function::FnOnce<()>>::call_once::{shim:vtable#0}
1,407,722,507 (99.93%)  /rustc/2d8144b7880597b6e6d3dfd63a9a9efae3f533d3/library/std/src/sys/backtrace.rs:std::sys::backtrace::__rust_begin_short_backtrace::<test::run_test::{closure#1}, ()>
1,407,722,299 (99.93%)  /rustc/2d8144b7880597b6e6d3dfd63a9a9efae3f533d3/library/test/src/lib.rs:std::sys::backtrace::__rust_begin_short_backtrace::<test::run_test::{closure#1}, ()>
1,407,722,298 (99.93%)  /rustc/2d8144b7880597b6e6d3dfd63a9a9efae3f533d3/library/test/src/lib.rs:test::run_test::{closure#0}
1,407,698,705 (99.93%)  /rustc/2d8144b7880597b6e6d3dfd63a9a9efae3f533d3/library/test/src/types.rs:test::run_test::{closure#0}
1,407,698,697 (99.93%)  /rustc/2d8144b7880597b6e6d3dfd63a9a9efae3f533d3/library/test/src/lib.rs:test::__rust_begin_short_backtrace::<core::result::Result<(), alloc::string::String>, fn() -> core::result::Result<(), alloc::string::String>>
1,407,698,688 (99.93%)  /rustc/2d8144b7880597b6e6d3dfd63a9a9efae3f533d3/library/core/src/ops/function.rs:test::__rust_begin_short_backtrace::<core::result::Result<(), alloc::string::String>, fn() -> core::result::Result<(), alloc::string::String>>
1,407,698,687 (99.93%)  /rustc/2d8144b7880597b6e6d3dfd63a9a9efae3f533d3/library/core/src/ops/function.rs:<ui::editor_frame_cost::{closure#0} as core::ops::function::FnOnce<()>>::call_once
1,100,386,735 (78.11%)  crates/mastering-ui/tests/ui.rs:<ui::editor_frame_cost::{closure#0} as core::ops::function::FnOnce<()>>::call_once
1,029,731,119 (73.10%)  egui-0.34.3/src/context.rs:<egui::context::Context>::tessellate
1,008,082,192 (71.56%)  epaint-0.34.3/src/tessellator.rs:<epaint::tessellator::Tessellator>::tessellate_shapes
1,001,998,092 (71.13%)  epaint-0.34.3/src/tessellator.rs:<epaint::tessellator::Tessellator>::tessellate_clipped_shape
  981,870,511 (69.70%)  epaint-0.34.3/src/tessellator.rs:<epaint::tessellator::Tessellator>::tessellate_shape
  557,455,282 (39.57%)  epaint-0.34.3/src/tessellator.rs:epaint::tessellator::stroke_and_fill_path
  535,292,644 (38.00%)  epaint-0.34.3/src/tessellator.rs:<epaint::tessellator::Tessellator>::tessellate_rect
  395,405,517 (28.07%)  ./string/../sysdeps/x86_64/multiarch/memmove-vec-unaligned-erms.S:__memcpy_avx_unaligned_erms [/usr/lib/x86_64-linux-gnu/libc.so.6]
  373,704,854 (26.53%)  egui-0.34.3/src/context.rs:<egui::context::Context>::run_ui_dyn
  373,292,521 (26.50%)  egui-0.34.3/src/context.rs:<egui::context::Context>::run_dyn
  338,922,177 (24.06%)  egui-0.34.3/src/context.rs:<egui::context::Context>::run_ui_dyn::{closure#1}
  334,504,808 (23.74%)  /home/claude/sonder-x8/crates/mastering-ui/src/lib.rs:mastering_ui::draw
```

