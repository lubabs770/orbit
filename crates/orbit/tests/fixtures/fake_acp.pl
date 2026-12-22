#!/usr/bin/env perl
# A fake ACP agent for tests: one JSON-RPC message per line on stdio.
# Every message it gets is appended to the file named by its argument.
use strict;
use warnings;
use JSON::PP;
$| = 1;
my $json = JSON::PP->new->canonical;
my $next = 1000;
open(my $log, '>>', $ARGV[0] // '/dev/null') or die;
$log->autoflush(1);

sub send_msg { print $json->encode($_[0]), "\n"; }
sub recv_msg {
    while (my $line = <STDIN>) {
        print $log $line;
        my $m = eval { decode_json($line) } or next;
        return $m;
    }
    exit 0;
}
sub update { send_msg({jsonrpc => "2.0", method => "session/update",
    params => {sessionId => "s1", update => $_[0]}}); }
sub chunk { update({sessionUpdate => "agent_message_chunk", content => {type => "text", text => $_[0]}}); }
# a request to the client; returns its reply
sub ask {
    my ($method, $params) = @_;
    my $id = $next++;
    send_msg({jsonrpc => "2.0", id => $id, method => $method, params => $params});
    while (1) {
        my $m = recv_msg();
        return $m if defined $m->{id} && !defined $m->{method} && $m->{id} == $id;
    }
}

print "some log noise that is not JSON\n";
while (1) {
    my $m = recv_msg();
    my $method = $m->{method} // next;
    my $id = $m->{id};
    if ($method eq "initialize") {
        send_msg({jsonrpc => "2.0", id => $id, result => {protocolVersion => 1, agentCapabilities => {}}});
    } elsif ($method eq "session/new") {
        send_msg({jsonrpc => "2.0", id => $id, result => {sessionId => "s1"}});
    } elsif ($method eq "session/prompt") {
        my $text = $m->{params}{prompt}[0]{text};
        if ($text =~ /^read (.*)/) {
            my $r = ask("fs/read_text_file", {sessionId => "s1", path => $1});
            chunk("read: " . ($r->{result}{content} // "ERROR " . $r->{error}{message}));
        } elsif ($text =~ /^write (\S+) (.*)/) {
            my $r = ask("fs/write_text_file", {sessionId => "s1", path => $1, content => "$2\n"});
            chunk(defined $r->{error} ? "write failed: $r->{error}{message}" : "wrote");
        } elsif ($text =~ /^perm/) {
            my $r = ask("session/request_permission", {sessionId => "s1",
                toolCall => {toolCallId => "c1", title => "run cargo test"},
                options => [{optionId => "yes", name => "Allow", kind => "allow_once"},
                            {optionId => "always", name => "Always", kind => "allow_always"},
                            {optionId => "no", name => "Reject", kind => "reject_once"}]});
            chunk("outcome: " . ($r->{result}{outcome}{optionId} // $r->{result}{outcome}{outcome}));
        } elsif ($text =~ /^tool/) {
            update({sessionUpdate => "tool_call", toolCallId => "t1", title => "Read x.rs", kind => "read", status => "pending"});
            update({sessionUpdate => "plan", entries => [{content => "look", status => "completed", priority => "high"},
                                                          {content => "fix", status => "pending", priority => "high"}]});
            update({sessionUpdate => "tool_call_update", toolCallId => "t1", status => "completed",
                content => [{type => "content", content => {type => "text", text => "line1\nline2\nline3"}}]});
            chunk("done");
        } elsif ($text =~ /^slow/) {
            chunk("thinking");
            my $c = recv_msg();  # wait for session/cancel
            send_msg({jsonrpc => "2.0", id => $id, result => {stopReason => "cancelled"}});
            next;
        } else {
            chunk("echo: ");
            chunk($text);
        }
        send_msg({jsonrpc => "2.0", id => $id, result => {stopReason => "end_turn"}});
    }
}
