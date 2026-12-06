// SPDX-License-Identifier: GPL-3.0-only

volatile long boundary_counter = 7;
__attribute__((aligned(16384))) volatile long* const boundary_relro_ptrs[2049] = {
    [0] = &boundary_counter,
    [2048] = &boundary_counter,
};

long boundary_read_ptrs(unsigned index) {
    return *boundary_relro_ptrs[index % 2049] + *boundary_relro_ptrs[2048];
}

long boundary_increment(void) {
    return ++boundary_counter;
}
