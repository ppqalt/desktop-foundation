// Test driver only. Invoked inside a disposable namespace with fixture PAM files.
#include <security/pam_appl.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
static int respond(int n,const struct pam_message **m,struct pam_response **r,void *unused) {
    (void)unused;
    if(n!=1 || m[0]->msg_style!=PAM_PROMPT_ECHO_OFF) return PAM_CONV_ERR;
    char *s=calloc(4097,1);
    if(!s)return PAM_BUF_ERR;
    size_t len=fread(s,1,4097,stdin);
    if(!len || len>4096 || ferror(stdin) || memchr(s,0,len)) {
        explicit_bzero(s,4097);free(s);return PAM_CONV_ERR;
    }
    *r=calloc(1,sizeof(**r));
    if(!*r){explicit_bzero(s,4097);free(s);return PAM_BUF_ERR;}
    (*r)->resp=s;
    return PAM_SUCCESS;
}
int main(void) {
    struct pam_conv conv={respond,NULL};
    pam_handle_t *p=NULL;
    int rc=pam_start("greetd","df-test",&conv,&p);
    if(rc!=PAM_SUCCESS)return 1;
    rc=pam_set_item(p,PAM_TTY,"tty1");
    if(rc==PAM_SUCCESS)rc=pam_authenticate(p,PAM_DISALLOW_NULL_AUTHTOK);
    if(rc==PAM_SUCCESS)rc=pam_acct_mgmt(p,0);
    if(rc==PAM_SUCCESS)rc=pam_setcred(p,PAM_ESTABLISH_CRED);
    if(rc==PAM_SUCCESS){
        rc=pam_open_session(p,0);
        if(rc==PAM_SUCCESS)rc=pam_close_session(p,0);
        int cleanup=pam_setcred(p,PAM_DELETE_CRED);
        if(rc==PAM_SUCCESS)rc=cleanup;
    }
    if(rc!=PAM_SUCCESS)fprintf(stderr,"Fixture PAM: %s\n",pam_strerror(p,rc));
    if(pam_end(p,rc)!=PAM_SUCCESS)return 1;
    return rc!=PAM_SUCCESS;
}
