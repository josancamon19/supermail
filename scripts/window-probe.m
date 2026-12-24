// This library observes only the temporary benchmark child with the given PID.
// It never inspects window titles, screenshots, mail contents or other profiles.
#import <AppKit/AppKit.h>
#import <libproc.h>
#import <sys/resource.h>
#import <mach/mach_time.h>

// Same public launch milestone for both apps, independent of window policies.
// This signal can precede the first visible window or an interactive inbox.
int appkit_finished(int pid) {
    @autoreleasepool {
        NSRunningApplication *app = [NSRunningApplication runningApplicationWithProcessIdentifier:pid];
        return app && app.finishedLaunching;
    }
}

int sample_main(int pid, double *rss, double *footprint, double *cpu) {
    struct rusage_info_v0 stats;
    if (proc_pid_rusage(pid, RUSAGE_INFO_V0, (rusage_info_t *)&stats)) return 0;
    mach_timebase_info_data_t scale;
    mach_timebase_info(&scale);
    *rss = stats.ri_resident_size / 1048576.0;
    *footprint = stats.ri_phys_footprint / 1048576.0;
    *cpu = ((double)stats.ri_user_time + stats.ri_system_time) *
           scale.numer / scale.denom / 1000000.0;
    return 1;
}

void close_test_app(int pid) {
    @autoreleasepool {
        NSRunningApplication *app = [NSRunningApplication runningApplicationWithProcessIdentifier:pid];
        [app terminate];
    }
}
