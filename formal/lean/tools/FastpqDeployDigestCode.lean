import FastpqDeployDigestOps

/-! Projected by digest.py from the release-test MIR. -/
namespace Fastpq.Security.DeployDigest.Code

def entry : Graph := [
  ⟨.start, [7640891576956012808, 13503953896175478587, 4354685564936845355, 11912009170470909681, 5840696475078001361, 11170449401992604703, 2270897969802886507, 6620516959819538809, 0, 0, 0, 1], [1]⟩,
  ⟨.feed, [2], [2]⟩,
  ⟨.feed, [3], [3]⟩,
  ⟨.consume, [], [4]⟩,
  ⟨.cleanup, [], []⟩]

def update : Graph := [
  ⟨.used, [0], [1, 5]⟩,
  ⟨.multiple, [128, 0, 0], [4, 2]⟩,
  ⟨.fast, [], [3]⟩,
  ⟨.jump, [], [12]⟩,
  ⟨.jump, [], [6]⟩,
  ⟨.jump, [], [6]⟩,
  ⟨.lead, [], [7]⟩,
  ⟨.full, [128], [13, 14]⟩,
  ⟨.jump, [], [9]⟩,
  ⟨.cut, [127, 0, 0], [18, 17]⟩,
  ⟨.trail, [], [11]⟩,
  ⟨.jump, [], [12]⟩,
  ⟨.stop, [], []⟩,
  ⟨.take, [0], [8]⟩,
  ⟨.jump, [], [9]⟩,
  ⟨.endPtr, [0], [20, 19]⟩,
  ⟨.rangeFail, [0], []⟩,
  ⟨.jump, [], [16]⟩,
  ⟨.inRange, [0], [16, 15]⟩,
  ⟨.rangeFail, [], []⟩,
  ⟨.rest, [], [10]⟩]

def finish : Graph := [
  ⟨.bitLength, [1024, 8], [9]⟩,
  ⟨.select, [0, 1], [12, 11, 6]⟩,
  ⟨.chunks, [0], [3]⟩,
  ⟨.zip, [8], [4]⟩,
  ⟨.jump, [], [5]⟩,
  ⟨.advance, [], [14]⟩,
  ⟨.invalid, [], []⟩,
  ⟨.swap, [], [15]⟩,
  ⟨.output, [], []⟩,
  ⟨.pad, [], [1]⟩,
  ⟨.compress, [], [2]⟩,
  ⟨.two, [], [13]⟩,
  ⟨.one, [], [10]⟩,
  ⟨.jump, [], [10]⟩,
  ⟨.nextTag, [0, 1], [8, 7, 6]⟩,
  ⟨.copyOut, [], [16]⟩,
  ⟨.jump, [], [5]⟩]

def blocks : Graph := [
  ⟨.empty, [0], [3, 1]⟩,
  ⟨.invoke, [], [2]⟩,
  ⟨.increment, [128], [4]⟩,
  ⟨.stop, [], []⟩,
  ⟨.saveCount, [], [3]⟩]

end Fastpq.Security.DeployDigest.Code
