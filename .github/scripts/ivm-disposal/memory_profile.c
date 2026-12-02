#define _GNU_SOURCE
#include <errno.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/resource.h>
#include <unistd.h>
#include <time.h>
static unsigned long ns(void) { struct timespec t; if(clock_gettime(CLOCK_MONOTONIC_RAW,&t)) abort(); return (unsigned long)t.tv_sec*1000000000ul+t.tv_nsec; }
static long faults(void) { struct rusage s;if(getrusage(RUSAGE_THREAD,&s)) abort();return s.ru_minflt; }
static void zeroize(unsigned char *v,size_t n) { memset(v,0,n); __asm__ __volatile__(""::"r"(v),"r"(n):"memory"); }
static void prefault(unsigned char *v,size_t n, int mode) {
    if(mode==0)return;
    size_t page=(size_t)sysconf(_SC_PAGESIZE);
    uintptr_t begin=((uintptr_t)v+page-1)/page*page;
    uintptr_t end=((uintptr_t)v+n)/page*page;
    if(end<=begin)abort();
    if((mode&1) && madvise((void *)begin,end-begin,MADV_HUGEPAGE))abort();
    if((mode&2) && madvise((void *)begin,end-begin,MADV_POPULATE_WRITE))abort();
}
int main(int argc,char**argv){
    if(argc!=5)return 1; int mode=atoi(argv[1]), full=atoi(argv[2]), erase=atoi(argv[3]),objects=atoi(argv[4]);
    size_t n=7*1024*1024; unsigned char *v[4]; if(objects>4||objects<1)return 1;
    for(int t=0;t<125;t++) {
        long f0=faults();unsigned long a=ns();
        for(int i=0;i<objects;i++){
            v[i]=calloc(n,1);if(!v[i])abort();prefault(v[i],n,mode);
            if(full)memset(v[i],0x5b,n);else{v[i][11]=71;v[i][n-8191]=83;v[i][n/2]=21;}
            __asm__ __volatile__(""::"r"(v[i]):"memory");
        }
        unsigned long b=ns();long f1=faults();
        for(int i=0;i<objects;i++){
            if(erase)explicit_bzero(v[i],n);else zeroize(v[i],n);
        }
        unsigned long c=ns(); long f2=faults();
        /* Custody control before deallocation: sample every byte with checksum once. */
        if(t==124)for(int i=0;i<objects;i++)for(size_t j=0;j<n;j++)if(v[i][j])abort();
        for(int i=0;i<objects;i++)free(v[i]); unsigned long d=ns(); long f3=faults();
        if(t>4 && t<124) printf("%d,%d,%d,%d,%lu,%lu,%lu,%lu,%ld,%ld,%ld\n",
             mode,full,erase,objects,(b-a)/objects,(c-b)/objects,(d-c)/objects,(d-a)/objects,f1-f0,f2-f1,f3-f2);
    }
}
