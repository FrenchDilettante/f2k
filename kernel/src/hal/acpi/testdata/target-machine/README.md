# The target machine's ACPI tables

This directory is the slot for the real target machine's tables (the HAL/UEFI/USB plan's survey, §2).
The host test `hal::acpi::tables::tests::the_target_machines_tables_parse` checks every `*.dat` file here: each must pass its checksum, and the MADT, FADT, HPET and MCFG must parse.
With no `*.dat` file here the test checks nothing.

To fill it, boot a Linux live USB stick on the target and run:

```sh
sudo acpidump -b      # writes apic.dat, facp.dat, hpet.dat, mcfg.dat, dsdt.dat, ssdt*.dat…
```

Copy every `.dat` file here as it is (keep the lower-case names `acpidump` gives them).
`acpidump -b` writes no RSDP and no addresses, so these files test the tables one by one, not the walk.
Keep the survey's other raw outputs in `.scratch/target/`.
