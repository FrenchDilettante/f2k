//! The host builds' file services: the table names them, the volume and the objects they act on
//! are the target's (the host tests exercise their pure parts: [`super::name`], [`super::info`]).

use super::super::call::{Handle, NtCall, NtResult, UserAddr, UserPtr};

unserved! {
    create_file(UserPtr<u32>, u32, UserAddr, UserAddr, UserPtr<u64>, u32, u32, u32, u32, UserAddr, u32);
    open_file(UserPtr<u32>, u32, UserAddr, UserAddr, u32, u32);
    read_file(Handle, Handle, UserAddr, UserAddr, UserAddr, UserAddr, u32, UserPtr<u64>, UserPtr<u32>);
    write_file(Handle, Handle, UserAddr, UserAddr, UserAddr, UserAddr, u32, UserPtr<u64>, UserPtr<u32>);
    flush_buffers_file(Handle, UserAddr);
    lock_file(Handle, Handle, UserAddr, UserAddr, UserAddr, UserPtr<u64>, UserPtr<u64>, u32, bool, bool);
    unlock_file(Handle, UserAddr, UserPtr<u64>, UserPtr<u64>, u32);
    query_information_file(Handle, UserAddr, UserAddr, u32, u32);
    set_information_file(Handle, UserAddr, UserAddr, u32, u32);
    query_directory_file(Handle, Handle, UserAddr, UserAddr, UserAddr, UserAddr, u32, u32, bool, UserAddr, bool);
    query_attributes_file(UserAddr, UserAddr);
    query_full_attributes_file(UserAddr, UserAddr);
    query_volume_information_file(Handle, UserAddr, UserAddr, u32, u32);
    create_named_pipe_file(UserPtr<u32>, u32, UserAddr, UserAddr, u32, u32, u32, u32, u32, u32, u32, u32, u32, UserPtr<u64>);
    fs_control_file(Handle, Handle, UserAddr, UserAddr, UserAddr, u32, UserAddr, u32, UserAddr, u32);
    device_io_control_file(Handle, Handle, UserAddr, UserAddr, UserAddr, u32, UserAddr, u32, UserAddr, u32);
}
