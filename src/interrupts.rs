//! Kernel interrupt infrastructure:
//! GDT + TSS (IST for double fault), IDT, 8259 PIC remap, PIT timer,
//! PS/2 keyboard (IRQ1) and PS/2 mouse (IRQ12).

use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use spin::Once;
use crate::serial_println;
use x86_64::instructions::segmentation::{Segment, CS, DS, ES, FS, GS, SS};
use x86_64::instructions::tables::load_tss;
use x86_64::registers::model_specific::Msr;
use x86_64::structures::gdt::{Descriptor, GlobalDescriptorTable, SegmentSelector};
use x86_64::structures::idt::{InterruptDescriptorTable, InterruptStackFrame, PageFaultErrorCode};
use x86_64::structures::tss::TaskStateSegment;
use x86_64::VirtAddr;

/// PIT frequency in Hz.
pub const TIMER_HZ: u64 = 100;

/// Timer ticks since boot (100 per second).
pub static TICKS: AtomicU64 = AtomicU64::new(0);

/// Set once GDT/IDT/PIC/PIT have been initialized by `init()`.
static IRQS_READY: AtomicBool = AtomicBool::new(false);

pub fn initialized() -> bool {
    IRQS_READY.load(Ordering::Acquire)
}

/// Number of keyboard IRQs received (diagnostics).
pub static KB_IRQS: AtomicU64 = AtomicU64::new(0);

const DOUBLE_FAULT_IST: usize = 0;
const STACK_SIZE: usize = 4096 * 5;

#[allow(dead_code)]
#[repr(align(16))]
struct Stack([u8; STACK_SIZE]);

static mut DF_STACK: Stack = Stack([0; STACK_SIZE]);

static TSS: Once<TaskStateSegment> = Once::new();
static GDT: Once<(GlobalDescriptorTable, Selectors)> = Once::new();
static IDT: Once<InterruptDescriptorTable> = Once::new();

#[derive(Clone, Copy)]
struct Selectors {
    code: SegmentSelector,
    data: SegmentSelector,
    tss: SegmentSelector,
}

// ---- Raw port I/O ---------------------------------------------------------

#[inline]
unsafe fn outb(port: u16, value: u8) {
    unsafe {
        core::arch::asm!("out dx, al", in("dx") port, in("al") value, options(nomem, nostack));
    }
}

#[inline]
unsafe fn inb(port: u16) -> u8 {
    let value: u8;
    unsafe {
        core::arch::asm!("in al, dx", out("al") value, in("dx") port, options(nomem, nostack));
    }
    value
}

fn io_wait() {
    // Port 0x80 is the classic POST/IO delay port.
    unsafe { outb(0x80, 0) };
}

const PIC1_CMD: u16 = 0x20;
const PIC1_DATA: u16 = 0x21;
const PIC2_CMD: u16 = 0xA0;
const PIC2_DATA: u16 = 0xA1;

// ---- GDT / TSS ------------------------------------------------------------

fn init_gdt() {
    let tss = TSS.call_once(|| {
        let mut tss = TaskStateSegment::new();
        let base = core::ptr::addr_of_mut!(DF_STACK) as u64;
        tss.interrupt_stack_table[DOUBLE_FAULT_IST] = VirtAddr::new(base + STACK_SIZE as u64);
        tss
    });

    let (gdt, sel) = GDT.call_once(|| {
        let mut gdt = GlobalDescriptorTable::new();
        let code = gdt.append(Descriptor::kernel_code_segment());
        let data = gdt.append(Descriptor::kernel_data_segment());
        let tss = gdt.append(Descriptor::tss_segment(tss));
        (gdt, Selectors { code, data, tss })
    });

    gdt.load();
    unsafe {
        CS::set_reg(sel.code);
        SS::set_reg(sel.data);
        DS::set_reg(sel.data);
        ES::set_reg(sel.data);
        FS::set_reg(sel.data);
        GS::set_reg(sel.data);
        load_tss(sel.tss);
    }
}

// ---- Exception handlers ---------------------------------------------------

fn fatal(msg: &str, error_code: Option<u64>, fault_addr: Option<u64>, frame: &InterruptStackFrame) -> ! {
    serial_println!();
    serial_println!("!!! CPU EXCEPTION: {} !!!", msg);
    if let Some(code) = error_code {
        serial_println!("error code    : {:#x}", code);
    }
    if let Some(addr) = fault_addr {
        serial_println!("fault address : {:#x}", addr);
    }
    serial_println!("{:#?}", frame);
    serial_println!("System halted.");

    let _ = crate::fb::try_print(format_args!("\n\n!!! CPU EXCEPTION: {} !!!\n", msg));
    if let Some(code) = error_code {
        let _ = crate::fb::try_print(format_args!("error code    : {:#x}\n", code));
    }
    if let Some(addr) = fault_addr {
        let _ = crate::fb::try_print(format_args!("fault address : {:#x}\n", addr));
    }
    let _ = crate::fb::try_print(format_args!("instruction   : {:#x}\n", frame.instruction_pointer.as_u64()));
    let _ = crate::fb::try_print(format_args!("stack pointer : {:#x}\n", frame.stack_pointer.as_u64()));
    let _ = crate::fb::try_print(format_args!("System halted.\n"));

    loop {
        x86_64::instructions::hlt();
    }
}

extern "x86-interrupt" fn divide_error_handler(frame: InterruptStackFrame) {
    fatal("divide error", None, None, &frame)
}

extern "x86-interrupt" fn debug_handler(frame: InterruptStackFrame) {
    fatal("debug exception", None, None, &frame)
}

extern "x86-interrupt" fn nmi_handler(frame: InterruptStackFrame) {
    fatal("non-maskable interrupt", None, None, &frame)
}

extern "x86-interrupt" fn overflow_handler(frame: InterruptStackFrame) {
    fatal("overflow", None, None, &frame)
}

extern "x86-interrupt" fn bound_range_handler(frame: InterruptStackFrame) {
    fatal("bound range exceeded", None, None, &frame)
}

extern "x86-interrupt" fn invalid_opcode_handler(frame: InterruptStackFrame) {
    fatal("invalid opcode", None, None, &frame)
}

extern "x86-interrupt" fn device_not_available_handler(frame: InterruptStackFrame) {
    fatal("device not available", None, None, &frame)
}

extern "x86-interrupt" fn invalid_tss_handler(
    frame: InterruptStackFrame,
    error_code: u64,
) {
    fatal("invalid TSS", Some(error_code), None, &frame)
}

extern "x86-interrupt" fn segment_not_present_handler(
    frame: InterruptStackFrame,
    error_code: u64,
) {
    fatal("segment not present", Some(error_code), None, &frame)
}

extern "x86-interrupt" fn stack_segment_handler(
    frame: InterruptStackFrame,
    error_code: u64,
) {
    fatal("stack-segment fault", Some(error_code), None, &frame)
}

extern "x86-interrupt" fn general_protection_handler(
    frame: InterruptStackFrame,
    error_code: u64,
) {
    fatal("general protection fault", Some(error_code), None, &frame)
}

extern "x86-interrupt" fn x87_floating_point_handler(frame: InterruptStackFrame) {
    fatal("x87 floating-point exception", None, None, &frame)
}

extern "x86-interrupt" fn alignment_check_handler(
    frame: InterruptStackFrame,
    error_code: u64,
) {
    fatal("alignment check", Some(error_code), None, &frame)
}

extern "x86-interrupt" fn machine_check_handler(frame: InterruptStackFrame) -> ! {
    fatal("machine check", None, None, &frame)
}

extern "x86-interrupt" fn simd_floating_point_handler(frame: InterruptStackFrame) {
    fatal("SIMD floating-point exception", None, None, &frame)
}

extern "x86-interrupt" fn virtualization_handler(frame: InterruptStackFrame) {
    fatal("virtualization exception", None, None, &frame)
}

extern "x86-interrupt" fn cp_protection_handler(
    frame: InterruptStackFrame,
    error_code: u64,
) {
    fatal("control protection exception", Some(error_code), None, &frame)
}

extern "x86-interrupt" fn hv_injection_handler(frame: InterruptStackFrame) {
    fatal("hypervisor injection exception", None, None, &frame)
}

extern "x86-interrupt" fn vmm_communication_handler(
    frame: InterruptStackFrame,
    error_code: u64,
) {
    fatal("VMM communication exception", Some(error_code), None, &frame)
}

extern "x86-interrupt" fn security_handler(
    frame: InterruptStackFrame,
    error_code: u64,
) {
    fatal("security exception", Some(error_code), None, &frame)
}

extern "x86-interrupt" fn double_fault_handler(
    frame: InterruptStackFrame,
    error_code: u64,
) -> ! {
    fatal("double fault", Some(error_code), None, &frame)
}

extern "x86-interrupt" fn page_fault_handler(
    frame: InterruptStackFrame,
    error_code: PageFaultErrorCode,
) {
    let addr = match x86_64::registers::control::Cr2::read() {
        Ok(a) => Some(a.as_u64()),
        Err(_) => None,
    };
    fatal("page fault", Some(error_code.bits()), addr, &frame)
}

extern "x86-interrupt" fn breakpoint_handler(frame: InterruptStackFrame) {
    // Non-fatal: report and return.
    serial_println!("[int3] breakpoint at {:#x}", frame.instruction_pointer.as_u64());
    let _ = crate::fb::try_print(format_args!("[int3] breakpoint at {:#x}\n", frame.instruction_pointer.as_u64()));
}

// ---- Hardware IRQ handlers ------------------------------------------------

fn eoi_master() {
    unsafe { outb(PIC1_CMD, 0x20) };
}

fn eoi_slave() {
    unsafe {
        outb(PIC2_CMD, 0x20);
        outb(PIC1_CMD, 0x20);
    }
}

extern "x86-interrupt" fn timer_handler(_frame: InterruptStackFrame) {
    TICKS.fetch_add(1, Ordering::Relaxed);
    eoi_master();
}

extern "x86-interrupt" fn keyboard_handler(_frame: InterruptStackFrame) {
    KB_IRQS.fetch_add(1, Ordering::Relaxed);
    // Drain up to 8 bytes (keyboard controller can buffer a few).
    // Status bit 5 marks data from the auxiliary (mouse) port; leave those
    // bytes for the IRQ12 handler so the mouse packet decoder stays in sync.
    for _ in 0..8 {
        let status = unsafe { inb(0x64) };
        if status & 1 == 0 || status & 0x20 != 0 {
            break;
        }
        let scancode = unsafe { inb(0x60) };
        crate::keyboard::handle_scancode(scancode);
    }
    eoi_master();
}

extern "x86-interrupt" fn mouse_handler(_frame: InterruptStackFrame) {
    crate::mouse::MOUSE_IRQS.fetch_add(1, Ordering::Relaxed);
    let abs = crate::vmmouse::enabled();
    for _ in 0..32 {
        let status = unsafe { inb(0x64) };
        if status & 1 == 0 || status & 0x20 == 0 {
            break;
        }
        let byte = unsafe { inb(0x60) };
        // In absolute vmmouse mode the PS/2 stream only carries the fake
        // notification packets (+1, 0); the real position is read through
        // the backdoor queue below.
        if !abs {
            crate::mouse::handle_byte(byte);
        }
    }
    if abs {
        crate::vmmouse::poll();
    }
    eoi_slave();
}

/// True if IRQ7 is actually in service on the given PIC (as opposed to a
/// spurious IRQ7/IRQ15). Reading ISR uses OCW3 = 0x0B.
fn pic_in_service_bit7(cmd_port: u16) -> bool {
    unsafe {
        outb(cmd_port, 0x0B);
        inb(cmd_port) & 0x80 != 0
    }
}

extern "x86-interrupt" fn irq7_handler(_frame: InterruptStackFrame) {
    // Spurious master IRQ7: do NOT send EOI if the ISR bit is clear.
    if pic_in_service_bit7(PIC1_CMD) {
        eoi_master();
    }
}

extern "x86-interrupt" fn irq15_handler(_frame: InterruptStackFrame) {
    // Spurious slave IRQ15: only EOI the master, never the slave.
    if pic_in_service_bit7(PIC2_CMD) {
        eoi_slave();
    } else {
        eoi_master();
    }
}

// ---- IDT ------------------------------------------------------------------

fn init_idt() {
    let idt = IDT.call_once(|| {
        let mut idt = InterruptDescriptorTable::new();

        idt.divide_error.set_handler_fn(divide_error_handler);
        idt.debug.set_handler_fn(debug_handler);
        idt.non_maskable_interrupt.set_handler_fn(nmi_handler);
        idt.breakpoint.set_handler_fn(breakpoint_handler);
        idt.overflow.set_handler_fn(overflow_handler);
        idt.bound_range_exceeded.set_handler_fn(bound_range_handler);
        idt.invalid_opcode.set_handler_fn(invalid_opcode_handler);
        idt.device_not_available.set_handler_fn(device_not_available_handler);
        idt.invalid_tss.set_handler_fn(invalid_tss_handler);
        idt.segment_not_present.set_handler_fn(segment_not_present_handler);
        idt.stack_segment_fault.set_handler_fn(stack_segment_handler);
        idt.general_protection_fault.set_handler_fn(general_protection_handler);
        idt.page_fault.set_handler_fn(page_fault_handler);
        idt.x87_floating_point.set_handler_fn(x87_floating_point_handler);
        idt.alignment_check.set_handler_fn(alignment_check_handler);
        idt.machine_check.set_handler_fn(machine_check_handler);
        idt.simd_floating_point.set_handler_fn(simd_floating_point_handler);
        idt.virtualization.set_handler_fn(virtualization_handler);
        idt.cp_protection_exception.set_handler_fn(cp_protection_handler);
        idt.hv_injection_exception.set_handler_fn(hv_injection_handler);
        idt.vmm_communication_exception.set_handler_fn(vmm_communication_handler);
        idt.security_exception.set_handler_fn(security_handler);

        // SAFETY: the IST index is valid and the stack is set up in init_gdt().
        unsafe {
            idt.double_fault
                .set_handler_fn(double_fault_handler)
                .set_stack_index(DOUBLE_FAULT_IST as u16);
        }

        // PIC IRQs are remapped to vectors 32..=47.
        idt[32].set_handler_fn(timer_handler);   // IRQ0: PIT
        idt[33].set_handler_fn(keyboard_handler); // IRQ1: PS/2 keyboard
        idt[39].set_handler_fn(irq7_handler);    // spurious master IRQ
        idt[44].set_handler_fn(mouse_handler);   // IRQ12: PS/2 mouse
        idt[47].set_handler_fn(irq15_handler);   // spurious slave IRQ

        idt
    });
    idt.load();
}

// ---- 8259 PIC / APIC / PIT / PS/2 -----------------------------------------

/// Disable the local APIC so legacy 8259 PIC interrupts reach the CPU directly.
fn disable_apic() {
    let mut msr = Msr::new(0x1B); // IA32_APIC_BASE
    unsafe {
        let cur = msr.read();
        // Clear EN (bit 11) and EXT/x2APIC (bit 10).
        msr.write(cur & !((1 << 11) | (1 << 10)));
    }
}

fn remap_pic() {
    unsafe {
        // Mask everything while remapping.
        outb(PIC1_DATA, 0xFF);
        outb(PIC2_DATA, 0xFF);

        outb(PIC1_CMD, 0x11);
        io_wait();
        outb(PIC2_CMD, 0x11);
        io_wait();

        // Vector offsets: master -> 0x20, slave -> 0x28.
        outb(PIC1_DATA, 32);
        io_wait();
        outb(PIC2_DATA, 40);
        io_wait();

        // Master IRQ2 has slave wired; slave cascades into IRQ2.
        outb(PIC1_DATA, 0x04);
        io_wait();
        outb(PIC2_DATA, 0x02);
        io_wait();

        // 8086 mode.
        outb(PIC1_DATA, 0x01);
        io_wait();
        outb(PIC2_DATA, 0x01);
        io_wait();
    }
}

fn init_pit(hz: u64) {
    let divisor = (1_193_182 / hz) as u16;
    unsafe {
        // Channel 0, lobyte/hibyte, mode 3 (square wave).
        outb(0x43, 0x36);
        outb(0x40, (divisor & 0xFF) as u8);
        outb(0x40, (divisor >> 8) as u8);
    }
}

/// Wait until the PS/2 controller output buffer is full (timeout ~100k spins).
fn ps2_wait_read() -> bool {
    for _ in 0..100_000 {
        if unsafe { inb(0x64) } & 1 != 0 {
            return true;
        }
    }
    false
}

fn ps2_wait_write() -> bool {
    for _ in 0..100_000 {
        if unsafe { inb(0x64) } & 2 == 0 {
            return true;
        }
    }
    false
}

fn ps2_write(port: u16, value: u8) -> bool {
    if !ps2_wait_write() {
        return false;
    }
    unsafe { outb(port, value) };
    true
}

/// Send a byte to the auxiliary (mouse) device via the 0xD4 prefix and
/// wait for the controller to accept it.
fn ps2_write_mouse(byte: u8) -> bool {
    if !ps2_write(0x64, 0xD4) {
        return false;
    }
    ps2_write(0x60, byte)
}

/// Drain the i8042 output buffer, discarding stale bytes.
unsafe fn ps2_flush() {
    for _ in 0..64 {
        if unsafe { inb(0x64) } & 1 == 0 {
            break;
        }
        let _ = unsafe { inb(0x60) };
    }
}

/// Read one response byte from the auxiliary device.
fn ps2_mouse_response() -> Option<u8> {
    for _ in 0..100_000 {
        io_wait();
        unsafe {
            let status = inb(0x64);
            if status & 1 != 0 && status & 0x20 != 0 {
                return Some(inb(0x60));
            }
        }
    }
    None
}

/// Send one mouse command and return its first response byte (normally ACK).
fn ps2_mouse_command(byte: u8) -> Option<u8> {
    if !ps2_write_mouse(byte) { return None; }
    ps2_mouse_response()
}

/// Fully initialize the i8042 PS/2 controller for IRQ1 keyboard and IRQ12
/// mouse input: enable both ports, controller IRQs, set-2 -> set-1
/// translation for the keyboard, and start keyboard/mouse scanning.
fn init_ps2() {
    unsafe {
        // Disable both ports while reconfiguring.
        ps2_write(0x64, 0xAD); // disable keyboard port
        ps2_write(0x64, 0xA7); // disable mouse port

        // Flush the output buffer.
        ps2_flush();

        // Read controller configuration byte.
        if ps2_write(0x64, 0x20) && ps2_wait_read() {
            let mut cfg = inb(0x60);
            cfg |= 0x40; // translation: scancode set 2 -> set 1
            cfg &= !0x10; // enable first port clock
            cfg |= 0x01; // enable IRQ1 for first port
            cfg |= 0x02; // enable IRQ12 for second (mouse) port
            cfg &= !0x20; // enable mouse clock
            if ps2_write(0x64, 0x60) {
                ps2_write(0x60, cfg);
            }
        }

        // Re-enable both ports.
        ps2_write(0x64, 0xAE); // keyboard
        ps2_write(0x64, 0xA8); // mouse (aux)

        // Tell the keyboard to enable scanning (0xF4); it replies with ACK 0xFA.
        ps2_write(0x60, 0xF4);
        for _ in 0..100_000 {
            io_wait();
            if inb(0x64) & 1 != 0 {
                let _ = inb(0x60);
                break;
            }
        }
        ps2_flush();

        // Reset defaults, then request the IntelliMouse wheel protocol using
        // the standard sample-rate sequence. Fall back to 3-byte packets if
        // the device does not identify as a wheel mouse.
        let _ = ps2_mouse_command(0xF6);
        let mut wheel = true;
        for rate in [200u8, 100, 80] {
            if ps2_mouse_command(0xF3) != Some(0xFA) || ps2_mouse_command(rate) != Some(0xFA) {
                wheel = false;
                break;
            }
        }
        if wheel {
            wheel = ps2_mouse_command(0xF2) == Some(0xFA)
                && matches!(ps2_mouse_response(), Some(0x03 | 0x04));
        }
        crate::mouse::set_wheel_mode(wheel);
        let _ = ps2_mouse_command(0xF4);
        ps2_flush();
    }
}


/// Re-arm the interrupt hardware after a UEFI firmware call that may have
/// reprogrammed the 8259 PIC, the PIT or the local APIC (notably GOP
/// `SetMode` on real firmware).  GDT/IDT and PS/2 state are left intact.
pub fn rearm_irqs() {
    let ints = x86_64::instructions::interrupts::are_enabled();
    x86_64::instructions::interrupts::disable();
    disable_apic();
    remap_pic();
    init_pit(TIMER_HZ);
    unsafe {
        // Master: unmask IRQ0 (timer), IRQ1 (keyboard), IRQ2 (cascade).
        // Slave:  unmask IRQ12 (mouse only).
        outb(PIC1_DATA, 0xF8);
        outb(PIC2_DATA, 0xEF);
    }
    if ints {
        x86_64::instructions::interrupts::enable();
    }
    IRQS_READY.store(true, Ordering::Release);
}

/// Initialize interrupts from scratch. Call once during early boot.
pub fn init() {
    x86_64::instructions::interrupts::disable();

    disable_apic();
    remap_pic();

    init_gdt();
    init_idt();
    init_pit(TIMER_HZ);
    init_ps2();
    // Switch the pointer to absolute position reporting when the QEMU
    // vmmouse device is available (still IRQ12, but no relative deltas).
    crate::vmmouse::init();

    unsafe {
        // Master: unmask IRQ0 (timer), IRQ1 (keyboard), IRQ2 (cascade).
        // Slave:  unmask IRQ12 (mouse only).
        outb(PIC1_DATA, 0xF8);
        outb(PIC2_DATA, 0xEF);
    }

    x86_64::instructions::interrupts::enable();
    IRQS_READY.store(true, Ordering::Release);
}
