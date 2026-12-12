//! The classes and windows: registration, creation, queries, positions, posting.

use core::mem::size_of;
use std::cell::Cell;
use std::vec::Vec;

use rtl::gdi::Rect;
use rtl::pod::Pod;
// The query service's refusal of an answer of another length.
use rtl::status::STATUS_INFO_LENGTH_MISMATCH;
use rtl::status::*;
use rtl::user::*;
use rtl::window::*;

use super::*;
use crate::class::WndClassExW;

pub unsafe extern "system" fn NtUserRegisterClassExWOW(
    class: *const WndClassExW,
    name: usize,
    flags: u32,
    narrow: u32,
    atom: *mut u32,
    wow: *mut u32,
) -> u32 {
    // SAFETY: the caller's structure.
    let class = unsafe { class.read() };
    let name = name_at(name);
    let menu = (class.menu_name >> 16 != 0).then(|| {
        // SAFETY: the caller's NUL-terminated menu name.
        unsafe { rtl::cstr::units_until_nul(class.menu_name as usize as *const u16) }.to_vec()
    });
    wm(|wm| {
        if wm.class(&name).is_some() {
            return CLASS_ALREADY_EXISTS;
        }
        // A 4.0-compatible registration naming no cursor the stand-ins hold is refused.
        if class.cursor != 0 && cursor_index(class.cursor).is_none() {
            return STATUS_INVALID_PARAMETER;
        }
        let value = match &name {
            Ok(_) => {
                wm.next_atom += 1;
                wm.next_atom
            }
            Err(atom) => *atom,
        };
        wm.classes.push(HostClass {
            atom: value,
            name: name
                .clone()
                .unwrap_or_else(|atom| format!("#{atom}").encode_utf16().collect()),
            class,
            menu,
            windows: 0,
            ansi: flags & REGISTER_ANSI_PROC != 0,
            narrow,
            extra: std::vec![0; class.cb_cls_extra.max(0) as usize],
        });
        // SAFETY: the caller's out-pointers.
        unsafe {
            atom.write(value as u32);
            wow.write(0);
        }
        STATUS_SUCCESS
    })
}

pub unsafe extern "system" fn NtUserUnregisterClass(name: usize, _instance: usize) -> u32 {
    let name = name_at(name);
    wm(|wm| {
        let Some(at) = wm.classes.iter().position(|c| match &name {
            Ok(units) => same_name(&c.name, units),
            Err(atom) => c.atom == *atom,
        }) else {
            return CLASS_DOES_NOT_EXIST;
        };
        if wm.classes[at].windows != 0 {
            return CLASS_HAS_WINDOWS;
        }
        wm.classes.remove(at);
        STATUS_SUCCESS
    })
}

pub unsafe extern "system" fn NtUserGetClassInfo(
    _instance: usize,
    name: usize,
    out: *mut WndClassExW,
    atom: *mut u32,
) -> u32 {
    let name = name_at(name);
    wm(|wm| {
        let Some(class) = wm.class(&name) else {
            return CLASS_DOES_NOT_EXIST;
        };
        let mut answer = class.class;
        answer.cb_size = 48;
        answer.class_name = 0;
        let form = if class.ansi {
            rtl::window::CLASS_INFO_ANSI_PROC
        } else {
            0
        };
        // SAFETY: the caller's structure and answer.
        unsafe {
            out.write(answer);
            atom.write(u32::from(class.atom) | form);
        }
        STATUS_SUCCESS
    })
}

pub unsafe extern "system" fn NtUserGetClassName(
    window: usize,
    buffer: *mut u8,
    max: u32,
    copied: *mut u32,
) -> u32 {
    wm(|wm| {
        let atom = match wm.window(window) {
            Ok(w) => w.atom,
            Err(status) => return status,
        };
        let name = wm.class(&Err(atom)).map_or(Vec::new(), |c| c.name.clone());
        let count = name.len().min((max as usize).saturating_sub(1));
        // SAFETY: the caller's buffer of `max` units, and its count.
        unsafe {
            if max != 0 {
                let units = buffer.cast::<u16>();
                for (at, &unit) in name[..count].iter().enumerate() {
                    units.add(at).write_unaligned(unit);
                }
                units.add(count).write_unaligned(0);
            }
            copied.write(count as u32);
        }
        STATUS_SUCCESS
    })
}

#[allow(clippy::too_many_arguments)]
pub unsafe extern "system" fn NtUserCreateWindowEx(
    ex_style: u32,
    class: usize,
    name: usize,
    style: u32,
    x: i32,
    y: i32,
    cx: i32,
    cy: i32,
    parent: usize,
    menu: usize,
    instance: usize,
    param: usize,
    version: u32,
    window: *mut u32,
) -> u32 {
    let class_name = name_at(class);
    let text = (name != 0).then(|| {
        // SAFETY: the caller's NUL-terminated name.
        unsafe { rtl::cstr::units_until_nul(name as *const u16) }.to_vec()
    });
    // SAFETY: the caller's out-pointer.
    unsafe { window.write(0) };
    let created = wm(|wm| {
        wm.created.push(Created {
            ex_style,
            class: class_name.clone(),
            name: text.clone(),
            version,
        });
        let Some(class) = wm.class(&class_name) else {
            return Err(CANNOT_FIND_WND_CLASS);
        };
        if style & 0x4000_0000 != 0 && parent == 0 {
            return Err(TLW_WITH_WSCHILD);
        }
        class.windows += 1;
        let (atom, proc, ansi) = match (class.narrow, ex_style & 0x8000_0000 != 0) {
            (narrow, true) if narrow != 0 => (class.atom, narrow, true),
            _ => (class.atom, class.class.wnd_proc as u32, class.ansi),
        };
        let extra = std::vec![0u8; class.class.cb_wnd_extra.max(0) as usize];
        let handle = wm.new_window_handle();
        let (x, y) = if x == i32::MIN { (0, 0) } else { (x, y) };
        wm.windows.push(HostWindow {
            handle,
            atom,
            proc,
            rect: Rect {
                left: x,
                top: y,
                right: x + cx,
                bottom: y + cy,
            },
            style: style & !WS_VISIBLE,
            ex_style: ex_style & !0x8000_0000,
            parent: if parent == 0 {
                DESKTOP_WINDOW
            } else if style & 0x4000_0000 != 0 {
                parent as u32
            } else {
                // A top-level window's parent is the desktop; the one it was given is its owner.
                DESKTOP_WINDOW
            },
            owner: if style & 0x4000_0000 == 0 && parent != 0 && parent != MESSAGE_WINDOW as usize {
                parent as u32
            } else {
                0
            },
            hidden_popup: false,
            visible: style & WS_VISIBLE != 0,
            alive: true,
            update: None,
            ansi,
            id: menu as u32,
            instance: instance as u32,
            extra,
            ..HostWindow::default()
        });
        let create = CreateStructW {
            create_params: param as u32,
            instance: instance as u32,
            menu: menu as u32,
            parent: parent as u32,
            cy,
            cx,
            y,
            x,
            style,
            name: 0,
            class: atom as u32,
            ex_style,
        };
        // SAFETY: the caller's out-pointer.
        unsafe { window.write(handle) };
        Ok((handle, proc, create, text))
    });
    let (handle, proc, create, text) = match created {
        Ok(created) => created,
        Err(status) => return status,
    };
    // The creation messages, called back as the kernel does, once the window manager is released.
    for message in [WM_NCCREATE, WM_CREATE] {
        call_back_create(
            handle,
            proc,
            message,
            create,
            text.as_deref().unwrap_or(&[]),
        );
    }
    STATUS_SUCCESS
}

/// A creation message to `proc` as the kernel's callback carries it: the message, the
/// CREATESTRUCTW and the name, NUL-terminated, in one block ([`crate::callback::serve`]).
fn call_back_create(hwnd: u32, proc: u32, message: u32, create: CreateStructW, name: &[u16]) {
    let head = rtl::callback::CallbackMsg {
        proc,
        hwnd,
        message,
        wparam: 0,
        lparam: 0,
    };
    let mut block = Vec::new();
    block.extend_from_slice(head.as_bytes());
    block.extend_from_slice(create.as_bytes());
    for &unit in name.iter().chain(&[0]) {
        block.extend_from_slice(&unit.to_ne_bytes());
    }
    if let Some(served) = crate::callback::serve(rtl::callback::FN_INLPCREATESTRUCT, &mut block) {
        wm(|wm| wm.answers.push((message, served.answer)));
    }
}

pub unsafe extern "system" fn NtUserDestroyWindow(window: usize) -> u32 {
    let status = wm(|wm| {
        let (atom, proc, handle) = match wm.window(window) {
            Ok(w) if w.proc == 0 => return STATUS_ACCESS_DENIED,
            Ok(w) => {
                w.alive = false;
                w.update = None;
                (w.atom, w.proc, w.handle)
            }
            Err(status) => return status,
        };
        if let Some(class) = wm.class(&Err(atom)) {
            class.windows -= 1;
        }
        for message in [WM_DESTROY, WM_NCDESTROY] {
            wm.sent.push_back(HostSent {
                hwnd: handle,
                message,
                wparam: 0,
                lparam: 0,
                proc,
            });
        }
        STATUS_SUCCESS
    });
    deliver_sent();
    status
}

pub unsafe extern "system" fn NtUserQueryWindow(
    window: usize,
    index: u32,
    answer: *mut u8,
    length: u32,
) -> u32 {
    let fits = match index {
        QUERY_WINDOW_INFO => length as usize == size_of::<WindowInfo>(),
        QUERY_WINDOW_VISIBLE | QUERY_WINDOW_PARENT | QUERY_WINDOW_MENU => length == 4,
        QUERY_WINDOW_DATA => length as usize == size_of::<WindowData>(),
        QUERY_WINDOW_TEXT => length >= 4 && length % 2 == 0,
        QUERY_WINDOW_LINKS => length as usize == size_of::<WindowLinks>(),
        QUERY_WINDOW_CLASS => length as usize == size_of::<WindowClass>(),
        QUERY_WINDOW_SCROLL_BARS => length as usize == size_of::<rtl::scroll::ScrollBars>(),
        index if index & (QUERY_WINDOW_EXTRA | QUERY_CLASS_EXTRA) != 0 => {
            length == 2 || length == 4
        }
        _ => return INVALID_INDEX,
    };
    if !fits {
        return STATUS_INFO_LENGTH_MISMATCH;
    }
    if index == QUERY_WINDOW_MENU {
        if let Err(status) = wm(|wm| wm.window(window).map(|_| ())) {
            return status;
        }
        let menu = window_menu(window) as u32;
        // SAFETY: the caller's buffer of the answer's length.
        unsafe { (answer as *mut u32).write_unaligned(menu) };
        return STATUS_SUCCESS;
    }
    wm(|wm| {
        let w = match wm.window(window) {
            Ok(w) => w.clone(),
            Err(status) => return status,
        };
        let bytes: Vec<u8> = if index & QUERY_WINDOW_EXTRA == 0 && index & QUERY_CLASS_EXTRA != 0 {
            let offset = (index & !QUERY_CLASS_EXTRA) as usize;
            let class = wm.classes.iter().find(|c| c.atom == w.atom);
            match class.and_then(|c| c.extra.get(offset..offset + length as usize)) {
                Some(bytes) => bytes.to_vec(),
                None => return INVALID_INDEX,
            }
        } else if index & QUERY_WINDOW_EXTRA != 0 {
            let offset = (index & !QUERY_WINDOW_EXTRA) as usize;
            match w.extra.get(offset..offset + length as usize) {
                Some(bytes) => bytes.to_vec(),
                None => return INVALID_INDEX,
            }
        } else if index == QUERY_WINDOW_DATA {
            WindowData {
                style: w.style,
                ex_style: w.ex_style,
                id: w.id,
                user_data: w.user_data,
                instance: w.instance,
                proc: w.proc,
                flags: if w.ansi { WINDOW_ANSI_PROC } else { 0 }
                    | if w.fnid == FNID_DIALOG {
                        WINDOW_DIALOG
                    } else {
                        0
                    },
                extra: w.extra.len() as u32,
                ..WindowData::default()
            }
            .as_bytes()
            .to_vec()
        } else if index == QUERY_WINDOW_TEXT {
            // The length, then the units that fit.
            let room = (length as usize - 4) / 2;
            let mut bytes = (w.text.len() as u32).to_le_bytes().to_vec();
            for unit in &w.text[..w.text.len().min(room)] {
                bytes.extend_from_slice(&unit.to_le_bytes());
            }
            bytes
        } else if index == QUERY_WINDOW_INFO {
            WindowInfo {
                size: 60,
                window: w.rect,
                client: w.rect,
                style: w.style | if w.visible { WS_VISIBLE } else { 0 },
                ex_style: w.ex_style,
                atom_window_type: w.atom,
                creator_version: 0x0400,
                ..WindowInfo::default()
            }
            .as_bytes()
            .to_vec()
        } else if index == QUERY_WINDOW_SCROLL_BARS {
            match host_bars(&w) {
                Some(bars) => bars.as_bytes().to_vec(),
                None => return NtStatus::from_win32(rtl::winerror::ERROR_NO_SCROLLBARS).0,
            }
        } else if index == QUERY_WINDOW_PARENT {
            w.parent.to_le_bytes().to_vec()
        } else if index == QUERY_WINDOW_LINKS {
            // The children of a parent in the order they were made: the first the top.
            let siblings: Vec<u32> = wm
                .windows
                .iter()
                .filter(|s| s.alive && s.parent == w.parent)
                .map(|s| s.handle)
                .collect();
            let at = siblings.iter().position(|&h| h == w.handle).unwrap_or(0);
            let child = wm
                .windows
                .iter()
                .find(|c| c.alive && c.parent == w.handle)
                .map_or(0, |c| c.handle);
            WindowLinks {
                parent: w.parent,
                owner: w.owner,
                child,
                next: siblings.get(at + 1).copied().unwrap_or(0),
                previous: at.checked_sub(1).map_or(0, |p| siblings[p]),
                last_active: 0,
            }
            .as_bytes()
            .to_vec()
        } else if index == QUERY_WINDOW_CLASS {
            let class = wm.classes.iter().find(|c| c.atom == w.atom);
            WindowClass {
                atom: u32::from(w.atom),
                style: class.map_or(0, |c| c.class.style),
                background: class.map_or(0, |c| c.class.background as u32),
                cb_wnd_extra: w.extra.len() as u32,
                cb_cls_extra: class.map_or(0, |c| c.extra.len() as u32),
                wnd_proc: class.map_or(0, |c| c.class.wnd_proc as u32),
                flags: if class.is_some_and(|c| c.ansi) {
                    CLASS_ANSI_PROC
                } else {
                    0
                },
                module: class.map_or(0, |c| c.class.instance as u32),
                icon: class.map_or(0, |c| c.class.icon as u32),
                icon_sm: class.map_or(0, |c| c.class.icon_sm as u32),
                cursor: class.map_or(0, |c| c.class.cursor as u32),
                menu_name: class.map_or(0, |c| c.class.menu_name as u32),
            }
            .as_bytes()
            .to_vec()
        } else {
            (w.visible as u32).to_le_bytes().to_vec()
        };
        // SAFETY: the caller's buffer of the answer's length.
        unsafe { core::ptr::copy_nonoverlapping(bytes.as_ptr(), answer, bytes.len()) };
        STATUS_SUCCESS
    })
}

pub unsafe extern "system" fn NtUserSetWindowFNID(window: usize, fnid: u32) -> u32 {
    wm(|wm| match wm.window(window) {
        Ok(w) if w.fnid == 0 && fnid != 0 => {
            w.fnid = fnid;
            STATUS_SUCCESS
        }
        Ok(_) => STATUS_INVALID_PARAMETER,
        Err(status) => status,
    })
}

pub unsafe extern "system" fn NtUserFindWindowEx(
    parent: usize,
    after: usize,
    class: usize,
    name: usize,
    found: *mut u32,
) -> u32 {
    let class = (class != 0).then(|| name_at(class));
    let title = (name != 0).then(|| {
        // SAFETY: the caller's NUL-terminated name.
        unsafe { rtl::cstr::units_until_nul(name as *const u16) }.to_vec()
    });
    let parent = if parent == 0 {
        DESKTOP_WINDOW
    } else {
        parent as u32
    };
    let answer = wm(|wm| {
        let atom = match &class {
            Some(name) => Some(wm.class(name).map_or(0, |c| c.atom)),
            None => None,
        };
        let mut started = after == 0;
        for w in wm.windows.iter().filter(|w| w.alive && w.parent == parent) {
            if !started {
                started = w.handle as usize == after;
                continue;
            }
            if atom.is_none_or(|a| a == w.atom) && title.as_ref().is_none_or(|t| *t == w.text) {
                return w.handle;
            }
        }
        0
    });
    // SAFETY: the caller's out-pointer.
    unsafe { found.write(answer) };
    STATUS_SUCCESS
}

/// SetParent's stand-in: the window reparented (`new_parent` 0 the desktop, MESSAGE_WINDOW the
/// message window), its old parent's handle answered; a loop in the new parent's chain refused
/// with STATUS_INVALID_PARAMETER, an unknown handle with STATUS_INVALID_HANDLE.
pub unsafe extern "system" fn NtUserSetParent(
    window: usize,
    new_parent: usize,
    old_parent: *mut u32,
) -> u32 {
    let answer = wm(|wm| {
        if wm.window(window).is_err() {
            return Err(STATUS_INVALID_HANDLE);
        }
        let message_window = MESSAGE_WINDOW as usize;
        let new = match new_parent {
            0 => DESKTOP_WINDOW,
            handle if handle == message_window => MESSAGE_WINDOW,
            handle => {
                if wm.window(handle).is_err() {
                    return Err(STATUS_INVALID_HANDLE);
                }
                handle as u32
            }
        };
        let mut current = new;
        while current != 0 {
            if current as usize == window {
                return Err(STATUS_INVALID_PARAMETER);
            }
            current = wm
                .windows
                .iter()
                .find(|w| w.alive && w.handle == current)
                .map_or(0, |w| w.parent);
        }
        let old = wm.window(window).unwrap().parent;
        wm.window(window).unwrap().parent = new;
        Ok(old)
    });
    match answer {
        Ok(old) => {
            // SAFETY: the caller's out-pointer.
            unsafe { old_parent.write(old) };
            STATUS_SUCCESS
        }
        Err(status) => status,
    }
}

/// GetAncestor's stand-in: GA_PARENT the window's real parent, GA_ROOT the top of its parent
/// chain (the walk stops at the desktop's and the message window's children), GA_ROOTOWNER the
/// end of its GetParent chain; the desktop answers 0, an unknown handle STATUS_INVALID_HANDLE, a
/// flag outside the GA_* range STATUS_INVALID_PARAMETER.
pub unsafe extern "system" fn NtUserGetAncestor(
    window: usize,
    flags: u32,
    ancestor: *mut u32,
) -> u32 {
    let answer = wm(|wm| {
        let Some(w) = wm
            .windows
            .iter()
            .find(|w| w.alive && w.handle as usize == window && window != 0)
        else {
            return Err(STATUS_INVALID_HANDLE);
        };
        if !(GA_PARENT..=GA_ROOTOWNER).contains(&flags) {
            return Err(STATUS_INVALID_PARAMETER);
        }
        if w.handle == DESKTOP_WINDOW {
            return Ok(0);
        }
        let parent_of = |wm: &Wm, handle: u32| {
            wm.windows
                .iter()
                .find(|w| w.alive && w.handle == handle)
                .map(|w| w.parent)
                .unwrap_or(0)
        };
        let answer = if flags == GA_PARENT {
            w.parent
        } else if flags == GA_ROOT {
            let mut current = w.handle;
            loop {
                let parent = parent_of(wm, current);
                if parent == 0 || parent == DESKTOP_WINDOW || parent == MESSAGE_WINDOW {
                    break current;
                }
                current = parent;
            }
        } else {
            // GA_ROOTOWNER: the stand-ins hold no owners, so the GetParent chain is the parent
            // chain of a child and ends at any other window.
            let mut current = w.handle;
            loop {
                let window = wm
                    .windows
                    .iter()
                    .find(|x| x.alive && x.handle == current)
                    .unwrap();
                let next = if window.style & WS_CHILD != 0 {
                    window.parent
                } else {
                    0
                };
                if next == 0 {
                    break current;
                }
                current = next;
            }
        };
        Ok(answer)
    });
    match answer {
        Ok(answer) => {
            // SAFETY: the caller's out-pointer.
            unsafe { ancestor.write(answer) };
            STATUS_SUCCESS
        }
        Err(status) => status,
    }
}

pub unsafe extern "system" fn NtUserSetTimer(
    _window: usize,
    id: u32,
    _elapse: u32,
    _func: usize,
    made: *mut u32,
) -> u32 {
    // SAFETY: the caller's out-pointer.
    unsafe { made.write(id.max(1)) };
    STATUS_SUCCESS
}

pub unsafe extern "system" fn NtUserKillTimer(_window: usize, _id: u32) -> u32 {
    STATUS_SUCCESS
}

/// SetClassLong: the class's extra bytes, GCL_STYLE, GCL_HBRBACKGROUND and GCL_WNDPROC; another
/// index is refused as unknown.
pub unsafe extern "system" fn NtUserSetClassLong(
    window: usize,
    index: i32,
    value: u32,
    previous: *mut u32,
) -> u32 {
    let answer = wm(|wm| {
        let atom = wm.window(window)?.atom;
        let class = wm
            .classes
            .iter_mut()
            .find(|c| c.atom == atom)
            .ok_or(INVALID_INDEX)?;
        if index >= 0 {
            let offset = index as usize;
            let bytes = class
                .extra
                .get_mut(offset..offset + 4)
                .ok_or(INVALID_INDEX)?;
            let old = u32::from_le_bytes(bytes.try_into().unwrap());
            bytes.copy_from_slice(&value.to_le_bytes());
            return Ok(old);
        }
        Ok(match index {
            -26 => core::mem::replace(&mut class.class.style, value),
            -10 => core::mem::replace(&mut class.class.background, value as usize) as u32,
            -24 => core::mem::replace(&mut class.class.wnd_proc, value as usize) as u32,
            _ => return Err(INVALID_INDEX),
        })
    });
    match answer {
        Ok(old) => {
            // SAFETY: the caller's out-pointer.
            unsafe { previous.write(old) };
            STATUS_SUCCESS
        }
        Err(status) => status,
    }
}

pub unsafe extern "system" fn NtUserSetWindowLong(
    window: usize,
    index: i32,
    value: u32,
    ansi: u32,
    previous: *mut u32,
    previous_ansi: *mut u32,
) -> u32 {
    let answer = wm(|wm| {
        let w = wm.window(window)?;
        if index >= 0 {
            let offset = index as usize;
            let bytes = w.extra.get_mut(offset..offset + 4).ok_or(INVALID_INDEX)?;
            let old = u32::from_le_bytes(bytes.try_into().unwrap());
            bytes.copy_from_slice(&value.to_le_bytes());
            return Ok((old, false));
        }
        let field = match index {
            GWL_STYLE => &mut w.style,
            GWL_EXSTYLE => &mut w.ex_style,
            GWL_ID => &mut w.id,
            GWL_USERDATA => &mut w.user_data,
            GWL_HINSTANCE => &mut w.instance,
            GWL_WNDPROC => {
                let old = (w.proc, w.ansi);
                w.proc = value;
                w.ansi = ansi != 0;
                return Ok(old);
            }
            _ => return Err(INVALID_INDEX),
        };
        Ok((core::mem::replace(field, value), false))
    });
    match answer {
        Ok((old, old_ansi)) => {
            // SAFETY: the caller's out-pointers.
            unsafe {
                previous.write(old);
                previous_ansi.write(old_ansi as u32);
            }
            STATUS_SUCCESS
        }
        Err(status) => status,
    }
}

pub unsafe extern "system" fn NtUserSetWindowWord(
    window: usize,
    index: i32,
    value: u32,
    previous: *mut u32,
) -> u32 {
    let answer = wm(|wm| {
        let w = wm.window(window)?;
        let offset = usize::try_from(index).map_err(|_| INVALID_INDEX)?;
        let bytes = w.extra.get_mut(offset..offset + 2).ok_or(INVALID_INDEX)?;
        let old = u16::from_le_bytes(bytes.try_into().unwrap());
        bytes.copy_from_slice(&(value as u16).to_le_bytes());
        Ok(old)
    });
    match answer {
        Ok(old) => {
            // SAFETY: the caller's out-pointer.
            unsafe { previous.write(old as u32) };
            STATUS_SUCCESS
        }
        Err(status) => status,
    }
}

pub unsafe extern "system" fn NtUserDefSetText(window: usize, text: usize) -> u32 {
    let units = if text == 0 {
        Vec::new()
    } else {
        // SAFETY: the caller's NUL-terminated text.
        unsafe { rtl::cstr::units_until_nul(text as *const u16) }.to_vec()
    };
    wm(|wm| status(wm.window(window).map(|w| w.text = units)))
}

pub unsafe extern "system" fn NtUserSetWindowPos(
    window: usize,
    _insert_after: usize,
    x: i32,
    y: i32,
    cx: i32,
    cy: i32,
    flags: u32,
) -> u32 {
    wm(|wm| {
        status(wm.window(window).map(|w| {
            if flags & 0x2 == 0 {
                let (width, height) = (w.rect.right - w.rect.left, w.rect.bottom - w.rect.top);
                w.rect = Rect {
                    left: x,
                    top: y,
                    right: x + width,
                    bottom: y + height,
                };
            }
            if flags & 0x1 == 0 {
                w.rect.right = w.rect.left + cx;
                w.rect.bottom = w.rect.top + cy;
            }
        }))
    })
}

/// GetWindowPlacement: the window's rectangle as its normal place, shown normal.
pub unsafe extern "system" fn NtUserGetWindowPlacement(
    window: usize,
    placement: *mut WindowPlacement,
) -> u32 {
    wm(|wm| {
        status(wm.window(window).map(|w| {
            let answer = WindowPlacement {
                length: 44,
                show_cmd: 1,
                min_x: -1,
                min_y: -1,
                max_x: -1,
                max_y: -1,
                normal: w.rect,
                ..WindowPlacement::default()
            };
            // SAFETY: the caller's structure.
            unsafe { placement.write(answer) };
        }))
    })
}

/// SetWindowPlacement: the window moved to its normal place.
pub unsafe extern "system" fn NtUserSetWindowPlacement(
    window: usize,
    placement: *const WindowPlacement,
) -> u32 {
    // SAFETY: the caller's structure.
    let placement = unsafe { placement.read() };
    if placement.length != 44 {
        return STATUS_INVALID_PARAMETER;
    }
    wm(|wm| status(wm.window(window).map(|w| w.rect = placement.normal)))
}

/// EndDeferWindowPos: each position through SetWindowPos's stand-in.
pub unsafe extern "system" fn NtUserEndDeferWindowPosEx(
    positions: *const WindowPos,
    count: u32,
) -> u32 {
    for at in 0..count as usize {
        // SAFETY: the caller's `count` positions.
        let pos = unsafe { positions.add(at).read() };
        // SAFETY: no pointers.
        let answer = unsafe {
            NtUserSetWindowPos(
                pos.hwnd as usize,
                pos.insert_after as usize,
                pos.x,
                pos.y,
                pos.cx,
                pos.cy,
                pos.flags,
            )
        };
        if answer != STATUS_SUCCESS {
            return answer;
        }
    }
    STATUS_SUCCESS
}

pub unsafe extern "system" fn NtUserMoveWindow(
    window: usize,
    x: i32,
    y: i32,
    cx: i32,
    cy: i32,
    _repaint: u32,
) -> u32 {
    wm(|wm| {
        status(wm.window(window).map(|w| {
            w.rect = Rect {
                left: x,
                top: y,
                right: x + cx,
                bottom: y + cy,
            }
        }))
    })
}

pub unsafe extern "system" fn NtUserShowWindow(
    window: usize,
    command: i32,
    previous: *mut u32,
) -> u32 {
    let answer = wm(|wm| {
        wm.window(window).map(|w| {
            let was = w.visible;
            w.visible = command != 0;
            // The min/max commands carry their style bits, as the kernel's decision sets them.
            match command {
                SW_SHOWMINIMIZED | SW_MINIMIZE | SW_SHOWMINNOACTIVE | SW_FORCEMINIMIZE => {
                    w.style = (w.style | WS_MINIMIZE) & !WS_MAXIMIZE;
                }
                SW_SHOWMAXIMIZED => {
                    w.style = (w.style | WS_MAXIMIZE) & !WS_MINIMIZE;
                }
                SW_SHOWNORMAL | SW_RESTORE | SW_SHOWDEFAULT => {
                    w.style &= !(WS_MINIMIZE | WS_MAXIMIZE);
                }
                _ => {}
            }
            if was {
                16
            } else {
                0
            }
        })
    });
    match answer {
        Ok(was) => {
            // SAFETY: the caller's out-pointer.
            unsafe { previous.write(was) };
            STATUS_SUCCESS
        }
        Err(status) => status,
    }
}

pub unsafe extern "system" fn NtUserShowWindowAsync(window: usize, command: i32) -> u32 {
    wm(|wm| status(wm.window(window).map(|w| w.visible = command != 0)))
}

/// The window itself for a point inside it, none outside: the stand-ins' windows have no children.
pub unsafe extern "system" fn NtUserChildWindowFromPointEx(
    parent: usize,
    x: i32,
    y: i32,
    _flags: u32,
    child: *mut u32,
) -> u32 {
    let rect = wm(|wm| {
        wm.windows
            .iter()
            .find(|w| w.alive && w.handle as usize == parent && parent != 0)
            .map(|w| w.rect)
    });
    let Some(rect) = rect else {
        return STATUS_INVALID_HANDLE;
    };
    let inside = x >= 0 && y >= 0 && x < rect.right - rect.left && y < rect.bottom - rect.top;
    // SAFETY: the caller's out-pointer.
    unsafe { child.write(if inside { parent as u32 } else { 0 }) };
    STATUS_SUCCESS
}

pub unsafe extern "system" fn NtUserPostMessage(
    window: usize,
    message: u32,
    wparam: u32,
    lparam: i32,
) -> u32 {
    wm(|wm| {
        if window != 0 {
            if let Err(status) = wm.window(window) {
                return status;
            }
        }
        wm.post(
            Msg {
                hwnd: window as u32,
                message,
                wparam,
                lparam,
                ..Msg::default()
            },
            0,
        );
        STATUS_SUCCESS
    })
}

pub unsafe extern "system" fn NtUserPostThreadMessage(
    thread: u32,
    message: u32,
    wparam: u32,
    lparam: i32,
) -> u32 {
    if thread != THREAD_ID.with(Cell::get) {
        return INVALID_THREAD_ID;
    }
    // SAFETY: no pointers.
    unsafe { NtUserPostMessage(0, message, wparam, lparam) }
}
