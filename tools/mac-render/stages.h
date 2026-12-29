// Probe only. Use the same units as proc_pid_rusage and the lab budget check.
#include <mach/mach.h>
#include <stdio.h>
static void mimoStage(const char *name) {
    task_vm_info_data_t v = {0};
    mach_msg_type_number_t n = TASK_VM_INFO_COUNT;
    if (task_info(mach_task_self(), TASK_VM_INFO, (task_info_t)&v, &n) == KERN_SUCCESS)
        fprintf(stderr, "MIMO_STAGE %s %llu %llu %llu %llu\n", name,
                (unsigned long long)v.resident_size, (unsigned long long)v.internal,
                (unsigned long long)v.external, (unsigned long long)v.reusable);
}
