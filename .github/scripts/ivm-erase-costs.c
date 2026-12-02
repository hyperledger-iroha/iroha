#define _GNU_SOURCE
#include <immintrin.h>
#include <errno.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/resource.h>
#include <unistd.h>
#include <time.h>
#include <pthread.h>
static pthread_barrier_t start_gate,end_gate;
static unsigned char *backing;
static unsigned long ticks(void){struct timespec ts;if(clock_gettime(CLOCK_MONOTONIC_RAW,&ts))abort();return (unsigned long)ts.tv_sec*1000000000ul+ts.tv_nsec;}
static long faults(void){struct rusage s;if(getrusage(RUSAGE_SELF,&s))abort();return s.ru_minflt;}
static int workers,backend;
static size_t size=7*1024*1024;
static void bulk(unsigned char *p,size_t n){memset(p,0,n);__asm__ __volatile__(""::"r"(p),"r"(n):"memory");}
__attribute__((target("avx2"))) static void nt256(unsigned char *p,size_t n){
 unsigned char *end=p+n;size_t first=(-(uintptr_t)p)&31;if(first>n)first=n;bulk(p,first);p+=first;
 __m256i z=_mm256_setzero_si256();while((size_t)(end-p)>=32){_mm256_stream_si256((__m256i*)p,z);p+=32;}
 _mm_sfence();bulk(p,end-p);
}
__attribute__((target("avx512f"))) static void nt512(unsigned char *p,size_t n){
 unsigned char *end=p+n;size_t first=(-(uintptr_t)p)&63;if(first>n)first=n;bulk(p,first);p+=first;
 __m512i z=_mm512_setzero_si512();while((size_t)(end-p)>=64){_mm512_stream_si512((__m512i*)p,z);p+=64;}
 _mm_sfence();bulk(p,end-p);
}
static void clear(int id){unsigned char*p=backing+size*id/workers;size_t n=backing+size*(id+1)/workers-p;
 if(backend==0)bulk(p,n);else if(backend==1)nt256(p,n);else nt512(p,n);}
static void *serve(void *arg){int id=(intptr_t)arg;for(;;){pthread_barrier_wait(&start_gate);if(!backing)break;clear(id);pthread_barrier_wait(&end_gate);}return NULL;}
int main(int nargs,char**v){
 if(nargs!=6)return 1;workers=atoi(v[1]);backend=atoi(v[2]);int huge=atoi(v[3]),count=atoi(v[4]),resident=atoi(v[5]);
 if(workers<1||workers>4||count<1||count>2)abort();
 if((backend==1&&!__builtin_cpu_supports("avx2"))||(backend==2&&!__builtin_cpu_supports("avx512f")))return 0;
 pthread_t th[4];if(pthread_barrier_init(&start_gate,NULL,workers)||pthread_barrier_init(&end_gate,NULL,workers))abort();
 for(int i=1;i<workers;i++)if(pthread_create(&th[i],NULL,serve,(void*)(intptr_t)i))abort();
 for(int k=0;k<100;k++){unsigned char*v[2];unsigned long t0=ticks();long f0=faults();
  for(int i=0;i<count;i++){v[i]=calloc(1,size);if(!v[i])abort();
    if(huge){uintptr_t a=((uintptr_t)v[i]+4095)&~4095ul,end=((uintptr_t)v[i]+size)&~4095ul;if(madvise((void*)a,end-a,MADV_HUGEPAGE))abort();}
    if(resident)memset(v[i],0xad,size);else{v[i][0]=17;v[i][size/2]=47;v[i][size-1]=92;}
    __asm__ __volatile__(""::"r"(v[i]):"memory");}
  unsigned long t1=ticks();long f1=faults();
  for(int i=0;i<count;i++){backing=v[i];if(workers>1)pthread_barrier_wait(&start_gate);clear(0);if(workers>1)pthread_barrier_wait(&end_gate);}
  unsigned long t2=ticks();long f2=faults();
  for(int i=0;i<count;i++){if(k==99)for(size_t j=0;j<size;j++)if(v[i][j])abort();free(v[i]);}
  unsigned long t3=ticks();
  if(k>=5&&k<99)printf("%d,%d,%d,%d,%d,%lu,%lu,%lu,%ld,%ld\n",workers,backend,huge,count,resident,(t1-t0)/count,(t2-t1)/count,(t3-t0)/count,f1-f0,f2-f1);
 }backing=NULL;if(workers>1)pthread_barrier_wait(&start_gate);for(int i=1;i<workers;i++)if(pthread_join(th[i],NULL))abort();
}
