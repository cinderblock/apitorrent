// CPU time per 1,402-byte UDP datagram on loopback: read one at a time or 32 per call.
#define _GNU_SOURCE
#include <stdio.h>
#include <string.h>
#include <time.h>
#include <sys/socket.h>
#include <sys/epoll.h>
#include <netinet/in.h>
#include <arpa/inet.h>
static double now(void){struct timespec t;clock_gettime(CLOCK_THREAD_CPUTIME_ID,&t);return t.tv_sec*1e9+t.tv_nsec;}
int main(void){
  int r=socket(AF_INET,SOCK_DGRAM|SOCK_NONBLOCK,0),s=socket(AF_INET,SOCK_DGRAM,0);
  struct sockaddr_in a={.sin_family=AF_INET,.sin_addr.s_addr=htonl(INADDR_LOOPBACK)};socklen_t l=sizeof a;
  bind(r,(void*)&a,l);getsockname(r,(void*)&a,&l);
  int ep=epoll_create1(0);struct epoll_event e={.events=EPOLLIN|EPOLLET},o[8];epoll_ctl(ep,EPOLL_CTL_ADD,r,&e);
  static char b[32][2048];struct mmsghdr m[32];struct iovec v[32];struct sockaddr_in f[32];
  for(int i=0;i<32;i++){v[i]=(struct iovec){b[i],2048};memset(&m[i],0,sizeof m[i]);m[i].msg_hdr=(struct msghdr){&f[i],sizeof f[i],&v[i],1};}
  double one=0,many=0,wake=0,snd=0;long n1=0,n2=0,nw=0,ns=0;char p[1402]={0};
  for(int k=0;k<60000;k++){
    double t=now();for(int i=0;i<32;i++)sendto(s,p,sizeof p,0,(void*)&a,l);snd+=now()-t;ns+=32;
    if(k&1){t=now();for(;;){socklen_t q=sizeof f[0];if(recvfrom(r,b[0],2048,0,(void*)&f[0],&q)<0)break;n1++;}one+=now()-t;}
    else{t=now();int g=recvmmsg(r,m,32,0,0);many+=now()-t;n2+=g>0?g:0;}
    t=now();epoll_wait(ep,o,8,0);wake+=now()-t;nw++;
  }
  printf("recvfrom %.0f ns/packet (%ld), recvmmsg(32) %.0f ns/packet (%ld), epoll_wait %.0f ns, sendto over loopback %.0f ns\n",one/n1,n1,many/n2,n2,wake/nw,snd/ns);
}
